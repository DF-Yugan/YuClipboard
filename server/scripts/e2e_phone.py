#!/usr/bin/env python3
"""Generate an Android device key pair, enroll it, and print what to patch into
/data/data/app.syncboard/files/config.json (used by the E2E check).

    CLIP_SECRET=... python server/scripts/e2e_phone.py --name "Redmi K80 Pro"
"""

import argparse
import base64
import hashlib
import hmac
import json
import os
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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--name", default="Redmi K80 Pro")
    args = ap.parse_args()

    key = Ed25519PrivateKey.generate()
    priv = key.private_bytes(
        serialization.Encoding.DER,
        serialization.PrivateFormat.PKCS8,
        serialization.NoEncryption(),
    )
    pub = key.public_key().public_bytes(
        serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo
    )
    raw = pub[-32:]
    body = json.dumps(
        {
            "pubkey": base64.urlsafe_b64encode(raw).decode().rstrip("="),
            "platform": "android",
            "name": args.name,
        }
    ).encode()
    req = urllib.request.Request(API + "/v1/enroll", data=body, method="POST")
    req.add_header("Content-Type", "application/json")
    req.add_header("X-Enroll-Code", enroll_code())
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            data = json.loads(r.read())["data"]
    except urllib.error.HTTPError as e:
        print("enroll failed:", e.code, e.read().decode())
        return 1
    print(
        json.dumps(
            {
                "cloud_enabled": "true",
                "cloud_device": data["device"],
                "cloud_priv": base64.b64encode(priv).decode(),
                "cloud_pub": base64.b64encode(pub).decode(),
                "cloud_notif": "true",
                "cloud_retention": "30",
                "cloud_mail": "true",
            },
            ensure_ascii=False,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
