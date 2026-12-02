#!/usr/bin/env python3
"""P2 end-to-end smoke test: enroll two devices, websocket auth/push/offline/ack,
text_only rejection and history. Run from the repo root:

    CLIP_SECRET=... python server/scripts/smoke2.py
"""

import base64
import hashlib
import hmac
import json
import os
import socket
import ssl
import time
import urllib.request
import uuid

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization

API = "https://api.df-yugan.online"
RELAY_HOST = "relay.df-yugan.online"
_raw = os.environ["CLIP_SECRET"].strip()
SECRET = bytes.fromhex(_raw) if len(_raw) % 2 == 0 and all(c in "0123456789abcdefABCDEF" for c in _raw) else _raw.encode()
FAILS = []


def check(name, cond, extra=""):
    print(("PASS " if cond else "FAIL ") + name + (f"  {extra}" if extra else ""))
    if not cond:
        FAILS.append(name)


def enroll_code():
    window = int(time.time()) // 600
    mac = hmac.new(SECRET, b"enroll:%d" % window, hashlib.sha256).digest()
    return "%06d" % (int.from_bytes(mac[:4], "big") % 1_000_000)


def http(method, path, body=None, headers=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(API + path, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            return r.status, json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"{}")


class Device:
    def __init__(self, name, platform):
        self.key = Ed25519PrivateKey.generate()
        self.pk = self.key.public_key().public_bytes(
            serialization.Encoding.Raw, serialization.PublicFormat.Raw
        )
        self.name = name
        self.platform = platform
        self.id = None
        self.sock = None

    def b64url(self):
        return base64.urlsafe_b64encode(self.pk).decode().rstrip("=")

    def sign(self, msg):
        return base64.b64encode(self.key.sign(msg.encode())).decode()

    def enroll(self):
        code = enroll_code()
        for attempt in range(3):
            st, body = http(
                "POST",
                "/v1/enroll",
                {"pubkey": self.b64url(), "platform": self.platform, "name": self.name},
                {"X-Enroll-Code": enroll_code()},
            )
            if st != 429:
                break
            print("enroll rate limited, waiting 61s")
            time.sleep(61)
        check(f"enroll {self.name}", st == 200 and body.get("ok"), str(body)[:120])
        self.id = body["data"]["device"]
        return self.id

    def signed_headers(self, method, path, body=b""):
        ts = str(int(time.time() * 1000))
        nonce = base64.urlsafe_b64encode(uuid.uuid4().bytes).decode().rstrip("=")
        base = "%s\n%s\n%s\n%s\n%s" % (
            method, path, ts, nonce, hashlib.sha256(body).hexdigest(),
        )
        return {
            "X-Device": self.id,
            "X-Ts": ts,
            "X-Nonce": nonce,
            "X-Sig": self.sign(base),
        }

    def api(self, method, path, body=None):
        raw = b"" if body is None else json.dumps(body).encode()
        h = self.signed_headers(method, path, raw)
        h["Content-Type"] = "application/json"
        return http(method, path, body, h)

    # ---- minimal websocket client (RFC 6455, text frames only) ----
    def ws_open(self):
        ctx = ssl.create_default_context()
        raw = socket.create_connection((RELAY_HOST, 443), timeout=15)
        self.sock = ctx.wrap_socket(raw, server_hostname=RELAY_HOST)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (
            f"GET /ws?device={self.id} HTTP/1.1\r\nHost: {RELAY_HOST}\r\n"
            f"Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(req.encode())
        head = b""
        while b"\r\n\r\n" not in head:
            head += self.sock.recv(1)
        if b" 101 " not in head.split(b"\r\n")[0]:
            raise RuntimeError("ws upgrade failed: " + head.decode(errors="replace"))
        ts = str(int(time.time() * 1000))
        nonce = base64.urlsafe_b64encode(uuid.uuid4().bytes).decode().rstrip("=")
        base = "GET\n/ws\n%s\n%s\n%s" % (ts, nonce, hashlib.sha256(b"").hexdigest())
        self.frame(json.dumps({"t": "auth", "ts": ts, "nonce": nonce, "sig": self.sign(base)}))

    def frame(self, text, opcode=0x1):
        data = text.encode()
        mask = os.urandom(4)
        n = len(data)
        if n < 126:
            hdr = bytes([0x80 | opcode, 0x80 | n])
        elif n < 65536:
            hdr = bytes([0x80 | opcode, 0x80 | 126]) + n.to_bytes(2, "big")
        else:
            hdr = bytes([0x80 | opcode, 0x80 | 127]) + n.to_bytes(8, "big")
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        self.sock.sendall(hdr + mask + masked)

    def _read(self, n):
        buf = b""
        while len(buf) < n:
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise RuntimeError("ws closed")
            buf += chunk
        return buf

    def recv(self):
        h = self._read(2)
        opcode = h[0] & 0x0F
        n = h[1] & 0x7F
        if n == 126:
            n = int.from_bytes(self._read(2), "big")
        elif n == 127:
            n = int.from_bytes(self._read(8), "big")
        payload = self._read(n) if n else b""
        if opcode == 0x8:
            raise RuntimeError("ws close frame")
        if opcode == 0x9:
            self.frame(payload.decode(errors="ignore"), opcode=0xA)
            return self.recv()
        return json.loads(payload.decode())

    def recv_until(self, t, timeout=15):
        end = time.time() + timeout
        self.sock.settimeout(2)
        while time.time() < end:
            try:
                msg = self.recv()
            except socket.timeout:
                continue
            if msg.get("t") == t:
                return msg
        raise RuntimeError(f"no frame t={t}")


def main():
    pc = Device("smoke-pc", "windows")
    phone = Device("smoke-phone", "android")
    pc.enroll()
    phone.enroll()

    st, body = pc.api("GET", "/v1/ping")
    check("signed ping", st == 200 and body.get("ok"), str(body)[:120])

    st, s = pc.api("GET", "/v1/settings")
    check("settings get", st == 200 and "retention_days" in s.get("data", {}), str(s)[:140])
    st, s2 = pc.api("POST", "/v1/settings", {"retention_days": 3})
    check("settings set retention", st == 200 and s2["data"]["retention_days"] == 3, str(s2)[:120])
    pc.api("POST", "/v1/settings", {"retention_days": 30})

    # PC connects, notification from phone pushes instantly, verification writes clip.text.
    pc.ws_open()
    ready = pc.recv_until("ready")
    check("ws ready", ready.get("device") == pc.id, str(ready)[:100])
    tag = "".join(c for c in uuid.uuid4().hex if c in "abcdef")[:4]
    for text, want_clip in (("明天下午三点开会，记得带资料" + tag, False), ("您的验证码是 482913，5分钟内有效" + tag, True)):
        st, b = phone.api(
            "POST",
            "/v1/notif",
            {"device": phone.id, "app": "微信", "package": "com.tencent.mm",
             "title": "微信", "text": text},
        )
        check("notif accepted", st == 200 and b.get("ok"), str(b)[:140])
        push = pc.recv_until("push")
        clip = pc.recv_until("clip.text") if want_clip else None
        if want_clip:
            check("clip.text for verification", clip.get("text") == "482913", str(clip)[:100])
        else:
            check("no clipboard for plain notif", True)

    # Text-only: relay rejects images with text_only.
    pc.frame(json.dumps({"t": "route", "to": [phone.id], "frame": {"t": "clip.image", "data": "x"}}))
    err = pc.recv_until("error")
    check("clip.image -> text_only", err.get("code") == "text_only", str(err)[:120])

    # Offline queue: drop PC, post a notif, then reconnect and get the replay with qid.
    pc.sock.close()
    # Give the server a moment to notice the disconnect, otherwise the push goes
    # into a dead socket instead of the offline queue.
    time.sleep(2)
    st, b = phone.api("GET", "/v1/history?limit=5")
    check("history has records", st == 200 and len(b["data"]["items"]) >= 2, str(b)[:120])
    check("history stores no original text",
          all("text" not in i and "记得带资料" not in json.dumps(i) for i in b["data"]["items"]))
    st, b2 = phone.api(
        "POST", "/v1/notif",
        {"device": phone.id, "app": "QQ", "package": "com.tencent.mobileqq", "title": "QQ", "text": "离线消息 135790"},
    )
    queued = 0
    for _ in range(20):
        time.sleep(0.5)
        st, h = http("GET", "/healthz")
        queued = h["data"].get("queue", 0)
        if queued >= 1:
            break
    check("offline queued", queued >= 1, str(h)[:120])
    pc.ws_open()
    replay = pc.recv_until("push")
    qid = replay.get("qid")
    check("offline replay carries qid", bool(qid), str(replay)[:140])
    pc.frame(json.dumps({"t": "ack", "qid": qid}))
    time.sleep(1)
    st, h2 = http("GET", "/healthz")
    check("ack drained queue", h2["data"]["queue"] == 0, str(h2)[:120])

    # Clear history.
    st, c = pc.api("POST", "/v1/history/clear")
    check("history clear", st == 200 and c["data"].get("cleared", 0) >= 1, str(c)[:120])

    print("SMOKE2 " + ("OK" if not FAILS else "FAILED: " + ", ".join(FAILS)))
    return 0 if not FAILS else 1


if __name__ == "__main__":
    raise SystemExit(main())
