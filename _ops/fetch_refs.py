"""并行下载参考项目源码包到 third_party/（仅用于本地研究，不入库）。

- 走系统代理（默认 127.0.0.1:7897，可用 HTTPS_PROXY 覆盖）
- 每个仓库：codeload tar.gz -> 临时文件 -> 解压 -> 删临时文件
- 断点/幂等：third_party/<repo> 已存在则跳过
- 无缓冲输出，便于后台观察进度
"""
import io
import os
import shutil
import sys
import tarfile
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor, as_completed

BASE = os.path.dirname(os.path.abspath(__file__))
DEST = os.path.join(os.path.dirname(BASE), "third_party")

REPOS = [
    "Jeric-X/SyncClipboard",
    "Jeric-X/syncclipboard-mobile",
    "shaklow/syncclipboard-xposed",
    "jd1378/otphelper",
    "tianma8023/XposedSmsCode",
    "copylee711/SyncBoard",
    "shrimqy/Sefirah",
    "localsend/localsend",
    "Sathvik-Rao/ClipCascade",
    "UniClipboard/UniClipboard",
]

PROXY = os.environ.get("HTTPS_PROXY", "http://127.0.0.1:7897")


def opener():
    return urllib.request.build_opener(
        urllib.request.ProxyHandler({"http": PROXY, "https": PROXY})
    )


def fetch(repo: str) -> tuple[str, str]:
    name = repo.split("/")[1]
    target = os.path.join(DEST, name)
    if os.path.isdir(target) and os.listdir(target):
        return name, "skip (exists)"
    url = f"https://codeload.github.com/{repo}/tar.gz/HEAD"
    last = None
    for attempt in range(3):
        try:
            t0 = time.time()
            req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
            with opener().open(req, timeout=90) as r:
                data = r.read()
            mb = len(data) / 1048576
            with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tf:
                tf.extractall(path=os.path.join(DEST, f".tmp_{name}"))
            root = os.path.join(DEST, f".tmp_{name}")
            inner = os.listdir(root)
            if len(inner) == 1 and os.path.isdir(os.path.join(root, inner[0])):
                os.rename(os.path.join(root, inner[0]), target)
                os.rmdir(root)
            else:
                os.rename(root, target)
            return name, f"ok {mb:.1f}MB {time.time()-t0:.0f}s"
        except Exception as e:  # noqa: BLE001
            last = f"{type(e).__name__}: {e}"
            time.sleep(2 + attempt * 3)
    return name, f"FAIL {last}"


def main():
    os.makedirs(DEST, exist_ok=True)
    print(f"目标 {DEST}，共 {len(REPOS)} 个仓库，代理 {PROXY}", flush=True)
    with ThreadPoolExecutor(max_workers=4) as ex:
        futs = {ex.submit(fetch, r): r for r in REPOS}
        for f in as_completed(futs):
            name, msg = f.result()
            print(f"[{name}] {msg}", flush=True)
    print("DONE", flush=True)


if __name__ == "__main__":
    sys.exit(main())
