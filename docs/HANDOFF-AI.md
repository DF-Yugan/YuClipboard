# 交接给另一个 AI 的提示词（可直接整段粘贴）

> 用途：把「YuClipboard（SyncBoard fork）云端中继 + AI 摘要 + QQ 邮件」这一阶段交给另一个 AI 实现。
> 使用方式：新会话第一条消息，把下面 `===== PROMPT START =====` 与 `===== PROMPT END =====` 之间整段贴过去，并附上仓库（或让它在同一台机器上打开）。

===== PROMPT START =====

你是这个项目的实现者。请先读完下面全部信息，再动手；动手前先用 3–5 句话复述你理解的现状与下一步，等我确认后再改代码。

## 你是谁、在哪个项目

- 仓库：`E:\Vibe Coding\clipbridge`（Windows，Git Bash/MSYS 环境），远端 `ssh://git@ssh.github.com:443/DF-Yugan/YuClipboard.git`，分支 `main`。
- 项目：**YuClipboard**，一个「手机 ↔ 电脑」剪贴板/文件同步工具。桌面是 Rust + Tauri 2（`desktop/`），安卓是 Kotlin + Compose（`android/`，包名 `app.syncboard`）+ LSPosed 模块（SystemUI 内跑引擎、写剪贴板、设备控制）。
- 最近提交：`beb65f9` 全局快捷键、`1d98dc3` NSIS 安装包、`3419337` 托盘与全文件权限提示、`424053c` 投屏、`b3b5500` 图片本地缓存与模块控件、`009bc1e` IPC 信任修复。工作区仅 `desktop/Cargo.lock` 未提交。
- 文档权威顺序：`docs/protocol-syncboard.md`（协议）→ `docs/architecture.md` → `docs/decisions.md` → `docs/HANDOFF.md` → 本阶段规格 `docs/cloud-relay-and-mail.md`（**必读，施工图就在里面**）。

## 本阶段要做什么（只做这些）

按 `docs/cloud-relay-and-mail.md` 的 P1–P5 实现：

1. **P1 服务器骨架**：阿里云上海 `8.159.140.16` 上部署 `clip-server`（Rust/axum），nginx 三个子域 `api.` / `relay.` / `status.`（A 记录已建，指向该 IP），systemd、`/healthz`、设备绑定接口。
2. **P2 手机通知 → 电脑**：手机通知上报 `POST /v1/notif` → 服务器 DeepSeek 摘要 → 落库 → WSS 推给电脑（通知，不写剪贴板）；`category=verification` 才额外下发 `clip.text` 写电脑剪贴板。历史留存天数可配、可手动清理。
3. **P3 QQ 邮件**：服务器用 IMAP IDLE 收 QQ 邮箱（`imap.qq.com:993`，授权码），摘要后推**电脑和手机**；验证码类同时写两端剪贴板。
4. **P4 局域网按需发现 + 两台电脑配对**：打开「添加设备」面板才组播（`224.0.0.171:53319`，TTL 1，连发 3 次），关闭即停；6 位配对码；设备列表通用化（PC 不显示投屏/短信等手机专属控件）。
5. **P5 收尾**：安装包/更新、文档、回归测试。

**已经拍板、不要改的需求**：

- 中继**只传文字**；图片/文件收到就回 `text_only`，客户端提示「仅局域网」。
- AI 用**服务器统一 DeepSeek key**，客户端不填 key；提示词放服务器 `/opt/clip-server/prompts/summarize.txt`（源：`E:\Vibe Coding\MailAssist\shared\prompts\extract_code.txt`，输出 `{"category","summary","code"}`，8 类分类，验证码只认 4–8 位纯数字）。
- 手机通知**只推电脑**；邮件推**电脑+手机**；除验证码外一律**通知**形式，不写剪贴板；邮件通知**不要**「打开邮件」深链。
- **原文不存库**，只存摘要/分类/验证码/来源/时间。
- 邮件只用 QQ 邮箱，账号配置在服务器；客户端只填授权码。
- 留存天数客户端可改（1/3/7/30/90/0=永久），服务器每小时清理；手动清理接口必须有。

## 环境与运维事实（照抄即可）

- 服务器：`8.159.140.16`，Ubuntu，2C2G。nginx 占 443，现有 `8091` 音乐后台、`8092` cover-api、`8093` relay。新服务端口 **8094**，只绑 `127.0.0.1`。
- **不要动** 8091/8092/8093 与现有 nginx `server` 块；改 nginx 前先备份并 `nginx -t`。
- 服务器规则在 `E:\aliyun\AGENTS.md` 与 `E:\aliyun\PROJECT-HANDOFF.md`：SSH key 在 `E:\Aliyun\aliyun_sh`（先复制到 Temp 并 `icacls` 收权）；密钥/口令放 `/etc/*.env`，**不要写进仓库**。
- 本机用 curl 测 `https://...` 会因 Windows schannel 返回 `000`，验证请用 `python -c "import urllib.request;print(urllib.request.urlopen('https://status.df-yugan.online/healthz').read())"` 或真机。
- 安卓设备：Redmi K80 Pro（`24122RKC7C`，Android 17/SDK 37，LSPosed 2.1.0），`adb -P 5039 -s 192.168.31.182:5555`。adb server 必须常驻（`adb -P 5039 nodaemon server &`），否则每条命令都重连、丢设备。
- 构建：
  - 桌面：`cd desktop && cargo build -p syncboard`（debug 秒级）。改 Tauri 壳要重启 `target/debug/syncboard.exe`；旧进程占用时用 `powershell -Command "Get-Process syncboard | Stop-Process -Force"`（`taskkill //F //IM` 在 MSYS 下会静默失败）。
  - 安卓：`cd android && ./gradlew assembleDebug`（40s–3min，**放后台**）。Maven 已配阿里云镜像，**别加 `--offline`**（会失败）。release 用 `./gradlew assembleRelease`（R8 后 3.79 MB），安装 `adb ... install -r`。
  - **不要**跑 `npx @tauri-apps/cli build --bundles nsis`（它会去 GitHub 下 NSIS，超时）；安装包用 `desktop/installer/syncboard.nsi` + `%LOCALAPPDATA%\tauri\NSIS\makensis.exe`，nsi 文件必须带 UTF-8 BOM。
- 桌面日志：`%APPDATA%\SyncBoard\app.log`、`stdout.log`；手机日志：`su 0 tail /data/data/app.syncboard/files/bridge.log`（release 不能 `run-as`）。

## 设计约束（必须遵守）

- 中继消息白名单：`clip.text` / `ping` / `pong` / `ack`；`clip.image`、`file.*`、`fs.*`、`pair*` 一律 `{"t":"error","code":"text_only"}`。
- 设备身份：Ed25519 密钥对 + 绑定码（`status.df-yugan.online` 显示 6 位一次性码，10 分钟轮换）；请求签名头 `X-Device/X-Ts/X-Nonce/X-Sig`，时间窗 ±300s，nonce 去重。
- 中继 WSS：`relay.df-yugan.online/ws`，nginx 要 `proxy_http_version 1.1` + `Upgrade/Connection` 头 + `proxy_read_timeout 3600s`。
- 离线队列：每设备 500 条/7 天，ack 后删除，最多重发 3 次。
- 存储：SQLite，表 `devices / notifications / ai_cache / mail_seen / offline / settings`；`notifications` 不含原文。
- 日志脱敏：不打印正文、不打印授权码。
- 内存目标：服务器 < 256 MB（`MemoryMax=256M`），桌面常驻增量 < 10 MB。
- 代码风格：Rust `cargo fmt`；Kotlin 跟随现有 `daemon/`、`ui/` 结构；提交信息用英文短句 + 中文说明可选，参考现有 `git log`。

## 验收（做完自己跑一遍）

1. 手机验证码短信 → 电脑 3s 内通知 + 剪贴板是验证码。
2. 微信消息 → 电脑 3s 内通知，剪贴板**不变**。
3. QQ 邮件 → 10s 内电脑和手机各一条通知；验证码邮件同样写两端剪贴板。
4. 关 Wi-Fi 用移动网络 → WSS 5s 内重连，离线通知补发。
5. 历史页显示摘要、按留存天数消失、手动清理为 0；DB 里查不到原文。
6. 中继收到 `clip.image` → 回 `text_only`，客户端提示不重试。
7. 回归：博客 `/`、`/admin`、`/cover-api/health`、`/relay/` 正常。

## 协作方式

- 先读 `docs/cloud-relay-and-mail.md` 与 `docs/protocol-syncboard.md`，复述计划给我确认，再按 P1→P5 顺序做。
- 每完成一个阶段：本地构建 → 真机验证 → 提交（`git add -A` 前先 `git status`）→ 用 1–2 句话汇报结果和剩余项。
- 遇到服务器操作（nginx/systemd/certbot）先说明要改什么、怎么回滚，再执行。
- 不要擅自改协议、不要擅自加依赖；需要新 crate 先说明理由。

===== PROMPT END =====
