"""本机用 code 模式走一遍配对协议，验证桌面端服务能自动接受并回 pair_ok。

用法: python _ops/pair_test.py [host] [port]
"""
import hashlib, json, os, socket, struct, sys, time

from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives import serialization


def send(sock, obj):
    b = json.dumps(obj, separators=(",", ":")).encode()
    sock.sendall(struct.pack(">I", len(b)) + b)


def recv(sock):
    hdr = b""
    while len(hdr) < 4:
        c = sock.recv(4 - len(hdr))
        if not c:
            raise EOFError("closed")
        hdr += c
    (n,) = struct.unpack(">I", hdr)
    buf = b""
    while len(buf) < n:
        c = sock.recv(n - len(buf))
        if not c:
            raise EOFError("closed")
        buf += c
    return json.loads(buf)


def b64(b):
    import base64
    return base64.b64encode(b).decode()


def main():
    host = sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1"
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 53317
    key = ec.generate_private_key(ec.SECP256R1())
    pub_c = key.public_key().public_bytes(
        serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint
    )
    nonce_c = os.urandom(32)
    s = socket.create_connection((host, port), timeout=10)
    send(s, {"t": "pair", "v": 1, "mode": "code", "id": "pairtest0001",
             "name": "PAIRTEST", "platform": "android",
             "pub": b64(pub_c), "nonce": b64(nonce_c)})
    resp = recv(s)
    print("server hello:", resp.get("t"), resp.get("name"))
    pub_s = __import__("base64").b64decode(resp["pub"])
    nonce_s = __import__("base64").b64decode(resp["nonce"])
    th = hashlib.sha256(pub_c + pub_s + nonce_c + nonce_s).digest()
    d = hashlib.sha256(b"syncboard/v1/code" + th).digest()
    code = "%06d" % (int.from_bytes(d[:4], "big") % 1_000_000)
    print("pairing code (phone would show):", code)
    s.settimeout(140)
    ok = recv(s)
    print("result:", ok)


if __name__ == "__main__":
    main()
