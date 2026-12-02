#!/usr/bin/env python3
"""Smoke test for clip-server P1: enroll + signed ping over HTTPS.

Usage:
  CLIP_SECRET=<hex> python smoke.py [https://api.df-yugan.online]
The secret must match /etc/clip-server.env on the server.
"""
import base64
import hashlib
import hmac
import json
import os
import sys
import time
import urllib.request

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization

BASE = (sys.argv[1] if len(sys.argv) > 1 else "https://api.df-yugan.online").rstrip("/")
SECRET = bytes.fromhex(os.environ["CLIP_SECRET"])


def b64u(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).decode().rstrip("=")


def enroll_code(ts: int) -> str:
    msg = f"enroll:{ts // 600}".encode()
    digest = hmac.new(SECRET, msg, hashlib.sha256).digest()
    return f"{int.from_bytes(digest[:4], 'big') % 1_000_000:06d}"


def request(method: str, path: str, body: bytes = b"", headers=None):
    req = urllib.request.Request(BASE + path, data=body or None, method=method)
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    if body:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.loads(resp.read() or b"{}")
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read() or b"{}")


def main() -> int:
    key = Ed25519PrivateKey.generate()
    pub = key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    )

    now = int(time.time())
    code = enroll_code(now)
    status, data = request(
        "POST",
        "/v1/enroll",
        json.dumps({"pubkey": b64u(pub), "platform": "linux", "name": "smoke"}).encode(),
        {"X-Enroll-Code": code},
    )
    print("enroll:", status, data)
    if status != 200 or not data.get("ok"):
        return 1
    device = data["data"]["device"]

    ts = str(int(time.time() * 1000))
    nonce = os.urandom(8).hex()
    body = b""
    base = f"GET\n/v1/ping\n{ts}\n{nonce}\n{hashlib.sha256(body).hexdigest()}"
    sig = b64u(key.sign(base.encode()))
    status, data = request(
        "GET",
        "/v1/ping",
        b"",
        {
            "X-Device": device,
            "X-Ts": ts,
            "X-Nonce": nonce,
            "X-Sig": sig,
        },
    )
    print("ping:", status, data)
    if status != 200 or data.get("data", {}).get("device") != device:
        return 1

    # replay must fail
    status, data = request(
        "GET",
        "/v1/ping",
        b"",
        {"X-Device": device, "X-Ts": ts, "X-Nonce": nonce, "X-Sig": sig},
    )
    print("replay:", status, data)
    if status == 200:
        print("FAIL: replayed nonce accepted")
        return 1
    print("SMOKE OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
