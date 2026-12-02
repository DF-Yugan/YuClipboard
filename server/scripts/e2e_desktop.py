#!/usr/bin/env python3
"""Enroll a desktop device on the relay and patch the local SyncBoard config.

Used for end-to-end checks on this machine (not part of the product):

    CLIP_SECRET=... python server/scripts/e2e_desktop.py --name E2E-PC
"""

import argparse
import hashlib
import hmac
import json
import os
import shutil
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
CONFIG = os.path.join(os.environ["APPDATA"], "SyncBoard", "config.json")


def enroll_code():
    window = int(time.time()) // 600
    mac = hmac.new(SECRET, b"enroll:%d" % window, hashlib.sha256).digest()
    return "%06d" % (int.from_bytes(mac[:4], "big") % 1_000_000)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--name", default="E2E-PC")
    ap.add_argument("--platform", default="windows")
    ap.add_argument("--restore", action="store_true")
    args = ap.parse_args()

    if args.restore:
        shutil.copyfile(CONFIG + ".bak", CONFIG)
        print("restored", CONFIG)
        return 0

    key = Ed25519PrivateKey.generate()
    priv = key.private_bytes(
        serialization.Encoding.Raw,
        serialization.PrivateFormat.Raw,
        serialization.NoEncryption(),
    )
    pub = key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    )
    body = json.dumps(
        {
            "pubkey": __import__("base64").urlsafe_b64encode(pub).decode().rstrip("="),
            "platform": args.platform,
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

    shutil.copyfile(CONFIG, CONFIG + ".bak")
    cfg = json.load(open(CONFIG, encoding="utf-8"))
    s = cfg.setdefault("settings", {})
    s["cloud_enabled"] = True
    s["cloud_device"] = data["device"]
    s["cloud_secret"] = priv.hex()
    s["cloud_notifications"] = True
    s["cloud_retention"] = 30
    s["cloud_mail"] = False
    json.dump(cfg, open(CONFIG, "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    print(json.dumps({"device": data["device"], "secret": priv.hex(), "name": args.name}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
