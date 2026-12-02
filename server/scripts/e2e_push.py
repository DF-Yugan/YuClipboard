#!/usr/bin/env python3
"""Push a fake phone notification to the relay (E2E helper).

    CLIP_SECRET=... python server/scripts/e2e_push.py "【腾讯科技】验证码 482913，5分钟内有效"
    CLIP_SECRET=... python server/scripts/e2e_push.py "微信：晚上一起吃饭"
"""

import base64
import hashlib
import hmac
import json
import os
import sys
import time
import urllib.error
import urllib.request

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

API = "https://api.df-yugan.online"
_raw = os.environ["CLIP_SECRET"].strip()
SECRET = (
    bytes.fromhex(_raw)
    if len(_raw) % 2 == 0 and all(c in "0123456789abcdefABCDEF" for c in _raw)
    else _raw.encode()
)


def enroll_code():
    window = int(time.time()) // 600
    mac = hmac.new(SECRET, b"enroll:%d" % window, hashlib.sha256).digest()
    return "%06d" % (int.from_bytes(mac[:4], "big") % 1_000_000)


def sha(body):
    return hashlib.sha256(body).hexdigest()


class Device:
    def __init__(self, name, platform="android"):
        self.key = Ed25519PrivateKey.generate()
        body = json.dumps(
            {
                "pubkey": base64.urlsafe_b64encode(self.key.public_key().public_bytes(
                    serialization.Encoding.Raw, serialization.PublicFormat.Raw
                )).decode().rstrip("="),
                "platform": platform,
                "name": name,
            }
        ).encode()
        req = urllib.request.Request(API + "/v1/enroll", data=body, method="POST")
        req.add_header("Content-Type", "application/json")
        req.add_header("X-Enroll-Code", enroll_code())
        try:
            with urllib.request.urlopen(req, timeout=15) as r:
                self.id = json.loads(r.read())["data"]["device"]
        except urllib.error.HTTPError as e:
            raise SystemExit("enroll failed: %s %s" % (e.code, e.read().decode()))

    def call(self, method, path, body_obj=None):
        body = b"" if body_obj is None else json.dumps(body_obj).encode()
        ts = int(time.time() * 1000)
        nonce = base64.urlsafe_b64encode(os.urandom(16)).decode().rstrip("=")
        base = "%s\n%s\n%d\n%s\n%s" % (method, path, ts, nonce, sha(body))
        sig = self.key.sign(base.encode())
        req = urllib.request.Request(
            API + path, data=None if method == "GET" else body, method=method
        )
        if body_obj is not None:
            req.add_header("Content-Type", "application/json")
        req.add_header("X-Device", self.id)
        req.add_header("X-Ts", str(ts))
        req.add_header("X-Nonce", nonce)
        req.add_header("X-Sig", base64.b64encode(sig).decode())
        with urllib.request.urlopen(req, timeout=15) as r:
            return json.loads(r.read())


def main():
    text = sys.argv[1] if len(sys.argv) > 1 else "【测试】验证码 482913"
    app = sys.argv[2] if len(sys.argv) > 2 else "短信"
    dev = Device("E2E-Phone")
    now = int(time.time() * 1000)
    res = dev.call(
        "POST",
        "/v1/notif",
        {
            "app": app,
            "package": "com.test.e2e",
            "title": app,
            "text": text,
            "ts": now,
        },
    )
    print("device", dev.id, "->", json.dumps(res, ensure_ascii=False))


if __name__ == "__main__":
    main()
