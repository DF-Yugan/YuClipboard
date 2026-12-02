# 给新接手的 AI 的提示词（直接复制整段发给它）

你是这个项目的实现者。先读完下面全部信息，再动手；动手前用 3–5 句话复述你理解的现状与下一步，等我确认后再改代码。遇到不确定、需要大改、或与已有决策冲突的地方，先停下来和我讨论，不要擅自决定。

## 项目

- 仓库：`E:\Vibe Coding\clipbridge`（Windows，Git Bash/MSYS），分支 `main`。
- 产品：**YuClipboard / SyncBoard**，手机 ↔ 电脑剪贴板与文件同步。
- 桌面：Rust + Tauri 2（`desktop/`，`core/` 引擎、`app/` 命令、`ui/` 纯 HTML/JS）。
- 安卓：Kotlin + Compose（`android/`，包 `app.syncboard`）+ LSPosed 模块（`android/app/src/main/java/app/syncboard/xposed/`，跑在 SystemUI）。
- 服务器：Rust + axum 的 `clip-server`，已部署在 `8.159.140.16`（nginx 443，`api.` / `relay.` / `status.df-yugan.online`）。

## 必读文档（按顺序）

1. `docs/HANDOFF-NEXT-AI.md` —— 现状、需求、坑位、里程碑（**最重要**）
2. `docs/cloud-relay-and-mail.md` —— 云端与邮件阶段的施工图
3. `docs/protocol-syncboard.md`、`docs/architecture.md`、`docs/decisions.md`、`docs/HANDOFF.md`

## 我（用户）本轮拍板的需求

1. 手机短信与 App 通知要**始终联网**做摘要，推给在线的电脑；不要把「云端中继」做成会关掉业务的开关。
2. 云端只做：通知摘要推送 + 验证码写电脑剪贴板 + QQ 邮箱。非局域网的剪贴板文字同步先不做。
3. 可能有**不止一台电脑**，都要同步且互不冲突。
4. 图片互传是**必须项**，且**只在局域网**；非局域网状态不自动同步图片（省流量），用户主动发图时排队等回到局域网。
5. 微信：长按输入框菜单是微信自己的，点「粘贴」会弹出微信的发送窗口；QQ：长按和粘贴都是系统原生菜单。适配靠「系统剪贴板里有一个可读的图片 URI」。
6. 接手前图片存在 App **私有目录**（`files/clip/`），通过 `content://app.syncboard.clip/<name>` 放剪贴板，**QQ 能读到**；去旧版本代码里找当时的实现。
7. 锁屏时电脑发来的内容：**暂存，解锁后自动写入**。
8. 截图自动复制：保留，默认开启。
9. 引擎放 App；SystemUI 模块只做剪贴板代理 + 设备操作（**不要**把同步引擎塞进 SystemUI）。
10. 界面显示最近一次同步时间与通道（局域网/云端）。
11. 历史只存摘要、按留存过期；验证码高亮 + 一键复制。
12. QQ 邮件支持免打扰（时间段/夜间静默）。
13. 云端支持一台手机绑多台电脑、分别推送。
14. 删掉 root 守护进程、`clip.txt` 轮询、开机脚本，回到「App 引擎 + 模块代理」。
15. 应用内「检查更新」走自己的服务器。
16. 不推 GitHub（本地提交即可）；服务器改动最后同步到 `E:\aliyun\PROJECT-HANDOFF.md`。

## 已部署、可直接用的服务器接口

- `POST /v1/enroll`（6 位轮换绑定码，码在 `https://status.df-yugan.online` 显示）
- `POST /v1/notif`（通知 → DeepSeek 摘要 → 落库 → WSS 推在线电脑；验证码额外写电脑剪贴板）
- `GET /v1/history`、`POST /v1/history/clear`
- `GET/POST /v1/settings`（留存天数 0/1/3/7/30/90、AI、邮箱）
- `GET /v1/devices`、`POST /v1/mail/test`、`GET /healthz`、`GET /ws`（WSS 中继）
- 签名头：`X-Device / X-Ts / X-Nonce / X-Sig`（Ed25519，±300 s，nonce 去重）。
- 中继只放行 `clip.text/ping/pong/ack`；`clip.image`、`file.*` 一律回 `{"t":"error","code":"text_only"}`。
- DeepSeek Key 仍缺失（`ai=false`，正则兜底）；不要自己去申请或写死 key。

## 环境命令

- SSH 服务器：`ssh clip`（已配别名，key 在 `C:/Users/12194/AppData/Local/Temp/ecs_key`）。
- 桌面构建：`cd desktop && cargo build -p syncboard`；旧进程：`powershell -NoProfile -Command "Get-Process syncboard | Stop-Process -Force"`。
- 安卓构建：`cd android && powershell -NoProfile -Command "& .\gradlew.bat --console=plain assembleDebug"`（**debug 约 25–30 s；release 含 R8 约 60–120 s，只在出包时用**）。
- 安装：`adb -P 5039 -s 192.168.31.182:5555 install -r <apk>`。
- 手机：Redmi K80 Pro（`24122RKC7C`，Android 17），**锁屏密码 114514**；锁屏时无法截图、剪贴板写入也会失败，测试前先解锁。
- adb 必须用 `-P 5039`。
- 日志：桌面 `%APPDATA%\SyncBoard\app.log`；手机 `/data/local/tmp/syncboard/daemon.log`、`/data/data/app.syncboard/files/bridge.log`；模块 `/data/user_de/0/com.android.systemui/files/yuclipboard.log`。
- 本机 `curl` 访问 443 返回 000（schannel），验证服务器用 `python urllib` 或真机。

## 已知坑（详见 HANDOFF-NEXT-AI.md 第 5 节）

1. 同步引擎一直不在 SystemUI 里，只有 `SystemUiEngine`（日志/剪贴板监听/状态 socket）；别再把引擎搬进 SystemUI。
2. 把守护进程跑成 root 会让剪贴板读写全断（Android 10+ 限制），表现是「只同步验证码」。
3. App 与守护进程双引擎会互相踢、桌面显示两台设备。
4. 后台 `setPrimaryClip` 被系统静默丢弃，必须由 SystemUI 模块写。
5. HyperOS 锁屏时会丢弃写入（连 system uid 也一样），必须暂存到 `ACTION_USER_PRESENT`。
6. 图片要「私有目录 + `ClipData.newUri` + `grantUriPermissions`」，QQ 才读得到；不要用 MediaStore 副本。
7. 构建失败几乎都是 Kotlin 小错（`ClipDescription.getMimeType(i)`、漏 import、改名漏改），先跑 `:app:compileDebugKotlin` 抓语法，别直接打包。
8. `desktop/dist` 若出现 NSIS「Error writing temporary file」，是目录 Low integrity，用两条 `icacls` 修复（见 HANDOFF 第 5.9 条）。

## 工作方式

- 每轮先复述计划，得到确认再改代码；**批量改完再构建**，优先 `assembleDebug`，出包才 `assembleRelease`。
- 不擅自改协议、不擅自加依赖；Rust 用 `cargo fmt`；Kotlin 跟随现有 `daemon/`、`ipc/`、`xposed/`、`ui/` 结构。
- 服务器改动先说明改动点与回滚方式；nginx 改动先备份并 `nginx -t`；密钥/授权码不进仓库。
- 每完成一个里程碑：本地提交（不推 GitHub）+ 真机验证 + 一两句话汇报。
- 验收清单见 `docs/HANDOFF-NEXT-AI.md` 第 8 节。

## 你接手的第一件事

当前工作区有一批**未提交、未编译验证**的改动（模块 `clipuri`、`ClipProvider` 私有目录、锁屏暂存、去 `clip.txt`、去守护进程依赖）。请先：

1. `git status` + `git diff` 看一遍这批改动；
2. 告诉我你打算「继续完成」还是「丢弃重做」；
3. 按里程碑 M1（单引擎回归）→ M2（图片互传）的顺序推进，先跑 `:app:compileDebugKotlin` 确认语法，再 `assembleDebug` 装机测试。
