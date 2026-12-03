# 交接给下一位 AI：需求、现状与已知问题

> 更新时间：2026-12-03 14:20（Asia/Shanghai）
> 仓库：`E:\Vibe Coding\clipbridge`（Windows / Git Bash），分支 `main`，HEAD `675eef1`
> 用途：给接手的新 AI（或未来的人）一份「读这一份就够」的上下文。配套提示词见 `docs/PROMPT-NEXT-AI.md`。

---

## 0. 一句话目标

**手机 ↔ 电脑剪贴板/文件同步**：文字、图片走局域网；云中继只负责**通知摘要、验证码、QQ 邮箱**，把手机收到的短信/通知/邮件摘要推到在线的电脑上。**图片互传是必须项，且只在局域网**。

---

## 1. 项目结构

| 目录 | 内容 |
|---|---|
| `desktop/` | Rust + Tauri 2 桌面端（`core/` 引擎与协议，`app/` 命令与界面，`ui/` 纯 HTML/JS） |
| `android/` | Kotlin + Compose 手机端（包名 `app.syncboard`），含 `daemon/`（同步引擎）、`ipc/`（本地 IPC、ContentProvider、前台服务）、`xposed/`（LSPosed 模块，跑在 SystemUI）、`ui/` |
| `server/` | Rust + axum 的 `clip-server`（云中继、通知摘要、QQ 邮件），部署在 8.159.140.16 |
| `docs/` | 协议、架构、决策、部署、交接文档 |

文档阅读顺序：`docs/cloud-relay-and-mail.md`（云端与邮件阶段施工图）→ `docs/protocol-syncboard.md` → `docs/architecture.md` → `docs/decisions.md` → `docs/HANDOFF.md` → 本文件。

---

## 2. 服务器现状（已部署、可用）

- 主机：`8.159.140.16`（Ubuntu 2C2G，nginx 443）；本地 SSH 别名 `clip`（key 在 `C:/Users/12194/AppData/Local/Temp/ecs_key`）。
- 服务：`clip-server`（Rust/axum），systemd 单元 `clip-server.service`，只监听 `127.0.0.1:8094`，`MemoryMax=256M`。
- 域名：`api.df-yugan.online`、`relay.df-yugan.online`（WebSocket）、`status.df-yugan.online`（绑定码状态页）。
- 数据：`/var/lib/clip-server/state.db`（SQLite，表 `devices / notifications / ai_cache / mail_seen / offline / settings`）；环境变量 `/etc/clip-server.env`（含 `CLIP_SECRET`）；AI 提示词 `/opt/clip-server/prompts/summarize.txt`。
- 接口（客户端签名：`X-Device / X-Ts / X-Nonce / X-Sig`，±300 s，nonce 去重）：

| 方法 | 路径 | 作用 |
|---|---|---|
| POST | `/v1/enroll` | 用 6 位轮换绑定码换设备 ID（码在 status 页显示，10 分钟轮换） |
| POST | `/v1/notif` | 手机通知上报：DeepSeek 摘要 → 落库 → WSS 推在线电脑；`category=verification` 额外写电脑剪贴板 |
| GET | `/v1/history` | 历史（只存摘要，不存原文） |
| POST | `/v1/history/clear` | 手动清空 |
| GET/POST | `/v1/settings` | 留存天数（0/1/3/7/30/90）、AI、邮箱开关；邮箱账号/授权码 |
| GET | `/v1/devices` | 已绑定设备与在线状态 |
| POST | `/v1/mail/test` | 测试 QQ 邮箱 IMAP 登录 |
| GET | `/healthz` | 匿名健康检查 |
| GET | `/ws` | 中继 WebSocket（只放行 `clip.text/ping/pong/ack`） |

- 服务端强制「只传文字」：收到 `clip.image`、`file.*`、`fs.*`、`pair*` 一律回 `{"t":"error","code":"text_only"}`。
- 离线队列：每设备 500 条 / 7 天，ack 后删除，最多重发 3 次。
- **DeepSeek Key 仍缺失**，服务器 `ai=false`，摘要走正则兜底（验证码 4–8 位数字 + 关键词上下文）。

---

## 3. 客户端现状

- 当前代码版本 0.6.0；正式签名尚未配置。0.6.0 Android 当前可安装产物是 debug APK，Windows/Android release 包待签名后生成。
- 已跑通（真机验证过）：局域网文字双向、局域网图片「电脑 → 手机」落盘、云端通知摘要推电脑、验证码写电脑剪贴板、QQ 邮件双端推送并以验证码形式写电脑剪贴板、离线补发、断网重连（约 2–3 s）、中继 `text_only`、历史/留存/清理、绑定码 enroll。
- 未完成/回归中：图片「手机 → 电脑」、截图自动复制、锁屏时远程写入、微信/QQ 粘贴体验、云端多电脑推送、应用内检查更新。

---

## 4. 用户本轮拍板的需求（原话答案，按编号）

| # | 需求 |
|---|---|
| 1 | **联网必须常驻**：手机短信与 App 通知要始终联网做摘要，推给在线的电脑；不要把「云端中继」做成会关掉业务的开关。 |
| 2 | 云端只做 **A：通知摘要推送 + 验证码写电脑剪贴板**，外加 **QQ 邮箱**。非局域网不做剪贴板文字同步（概率低，先不做）。 |
| 3 | **A：可能不止一台电脑**，都要同步且互不冲突。 |
| 4 | 微信：长按输入框弹出的是**微信自己的菜单**，点粘贴后图片会弹出微信的发送窗口；QQ：长按菜单和粘贴菜单都是**系统原生**的。适配方式要参考接手前的实现（见第 5 节第 5 条）。 |
| 5 | 接手前图片存在 **App 私有 clipboard 目录**，且 **QQ 能读到**——去旧版本代码里找当时的做法。 |
| 6 | **A**：锁屏时电脑发来的内容暂存，解锁后自动写入。 |
| 7 | **A**：截图自动复制保留、默认开启。 |
| 8 | **A**：引擎放 App（模块只做剪贴板代理 + 设备操作），即「初版形态」。 |
| 9 | **B**：界面显示最近一次同步时间与通道（局域网/云端）。 |
| 10 | **A+B**：历史只存摘要，按留存过期；验证码高亮并提供一键复制。 |
| 11 | **A+B**：先用规则兜底，等用户提供 DeepSeek Key 后启用 AI。 |
| 12 | **B**：QQ 邮件支持免打扰（时间段/夜间静默）。 |
| 13 | **B**：云端支持一台手机绑多台电脑，分别推送。 |
| 14 | 用户**主动**互发图片：排队等回到局域网再发；**非局域网状态不自动同步图片**（省流量）。 |
| 15 | **A**：删掉 root 守护进程、`clip.txt` 轮询、开机脚本，回到「App 引擎 + 模块代理」。 |
| 16 | **B**：应用内「检查更新」走自己的服务器。 |

---

## 5. 已知问题与踩过的坑（很重要，别重复）

1. **「引擎在 SystemUI」是误解**：`android/app/src/main/java/app/syncboard/xposed/` 只有 `Module.kt`、`SystemUiEngine.kt`、`DeviceOpsModule.kt`；`SystemUiEngine` 只有日志、剪贴板监听/轮询、状态 socket（`LocalServerSocket`），没有 `Engine` 实例。同步引擎一直在 `android/app/src/main/java/app/syncboard/daemon/Engine.kt`，由 App 进程（`LsposedSyncService`）或 `app_process` 运行。提交 `f8b5ea0 feat(android): SystemUI 内最小引擎（日志/剪贴板监听/状态 socket）` 的「最小引擎」指的是这三件事。**建议把 `SystemUiEngine` 改名为 `SystemUiBridge`**，避免继续误导。
2. **root 守护进程导致剪贴板双向全断**：为读短信数据库（`/data/user_de/0/com.android.providers.telephony/databases/mmssms.db`）把守护进程跑成 root，而 Android 10+ 只允许 system/shell/前台进程在后台读写剪贴板 → 手机复制的文字读不到（表现：只有验证码能同步，因为验证码走通知/云端）。修复方向：引擎回到 App 进程，剪贴板的读/写交给 SystemUI 模块。
3. **双引擎互相踢**：App 引擎与守护进程同时跑 → 两个 device id 交替连接，桌面出现两台同名设备、连接反复断开。`desktop/app/src/main.rs` 的 `state_json()` 已按「名称+地址」去重显示；根治是只留一个引擎。
4. **后台 `setPrimaryClip` 被系统静默丢弃**：App 在后台写剪贴板无效（不抛异常）。文字/图片写入都应由 SystemUI 模块执行（system uid）。
5. **图片写入的正确形态**：历史可行做法是 App 把 PNG 写进**私有目录**（`files/clip/`），再用 `ClipData.newUri("content://app.syncboard.clip/<name>")` 放到剪贴板；`ClipProvider` 需 `android:exported="true"` + `android:grantUriPermissions="true"`，系统会临时授予粘贴方读权限，**QQ 因此能读到（相册里看不到）**。MediaStore 副本方案会多留文件，且不是历史形态。
6. **微信 vs QQ**：微信用自己的粘贴菜单/发送窗口，读取的是系统剪贴板里的图片 URI；QQ 完全用系统原生菜单。两者都依赖「剪贴板里有一个可读的图片 URI」，所以第 5 条是关键；微信可能需要额外确认图片 MIME 为 `image/*`（`ClipDescription` 里同时带 `image/png` 与 `image/*`）。
7. **HyperOS 锁屏/休眠会丢弃写入**：`KeyguardManager.isKeyguardLocked || !PowerManager.isInteractive` 时，连 system uid 的 `setPrimaryClip` 都会静默失败（回读为空）。需要在模块里暂存，注册 `ACTION_USER_PRESENT` 解锁后重放。
8. **构建耗时是主要瓶颈**：`assembleRelease`（含 R8）约 60–120 s；`assembleDebug` 约 25–30 s；`compileDebugKotlin`（只查语法）约 10–15 s。没有「免构建」的办法（APK 要重新签名与重装，SystemUI 模块还要重启 SystemUI 才生效）。**策略：批量改 → 先 `compileDebugKotlin` 抓语法 → 一次 `assembleDebug` → 真机验证；只在出包时 `assembleRelease`。** 常见失败都是 Kotlin 小错（`ClipDescription.getMimeType(i)` 不是属性/下标、漏 `import`、改名漏改），一次错误就多烧一次完整构建。
9. **安装包 NSIS 失败**：`desktop/dist` 目录曾被标为 **Low integrity** 且有 `Everyone:(DENY)(DC)`，导致 `SyncBoard-Setup-0.5.0.exe` 报「Error writing temporary file」，静默安装退出码 2。修复：
   ```bat
   icacls "E:\Vibe Coding\clipbridge\desktop\dist" /remove:d Everyone
   icacls "E:\Vibe Coding\clipbridge\desktop\dist" /setintegritylevel "(OI)(CI)M"
   ```
10. **adb 注意**：必须用 `-P 5039`（`adb -P 5039 -s 192.168.31.182:5555`）；`adb connect 192.168.31.182:5555` 默认连 5037 端口会显示 connected 但没有设备。手机锁屏密码 **114514**；锁屏状态下无法截图、剪贴板写入也会失败，测试前先解锁。
11. **HyperOS 日志**：`logcat` 被禁用（`adb shell logcat -d` 0 行），手机端日志看 `/data/local/tmp/syncboard/daemon.log`（守护进程）与 `/data/data/app.syncboard/files/bridge.log`（App 进程），模块日志在 `/data/user_de/0/com.android.systemui/files/yuclipboard.log`。
12. **本机 curl 访问 443 返回 000**（schannel），验证服务器请用 `python urllib` 或真机。
13. **桌面 UI 是纯 HTML/JS**（`desktop/app/ui/`），没有前端构建步骤；改完重启桌面 App 即可（不用重编 Rust，除非改 `app/` 的 Rust 命令）。
14. **桌面设备卡重复**已修（`state_json()` 按名称+地址去重，提交 `675eef1`）。

---

## 6. 当前未提交的改动（工作区里，别当成已完成）

`git status` 显示以下文件已改、**尚未成功编译与真机验证**：

- `android/app/src/main/java/app/syncboard/xposed/DeviceOpsModule.kt`：新增 `clipuri` op（用内容 URI 设置图片剪贴板，带锁屏暂存）。
- `android/app/src/main/java/app/syncboard/daemon/DeviceClient.kt`：`setClipUri` 替换旧的 `setImageClip(png)`。
- `android/app/src/main/java/app/syncboard/daemon/ClipboardBridge.kt`：新增 `stageImage(png)` → 写 `files/clip/` 并返回 URI。
- `android/app/src/main/java/app/syncboard/daemon/Engine.kt`：图片先 `stageImage` 再交给模块；通知上报改为「已绑定即上报」（不再受 `cloudEnabled` 限制）。
- `android/app/src/main/java/app/syncboard/daemon/Config.kt`：`cloudNotif` 默认 `true`。
- `android/app/src/main/java/app/syncboard/ipc/ClipProvider.kt`：改为直接从 `files/clip/` 提供文件（不再走守护进程）。
- `android/app/src/main/AndroidManifest.xml`：`ClipProvider` 加 `android:grantUriPermissions="true"`。
- `android/app/src/main/java/app/syncboard/xposed/SystemUiEngine.kt`：去掉向 `clip.txt` 写文件（只保留广播）。
- `android/app/src/main/java/app/syncboard/daemon/Main.kt`、`ipc/LsposedSyncService.kt`：接线新的 `setClipUri` 回调、去掉 `watchModuleClip`。

> 接手时先决定：**继续完成这批改动**，还是 `git stash` 丢弃后按第 4 节需求重做。建议完成——它已经覆盖了「模块写图片剪贴板 + 锁屏暂存 + 去 clip.txt」三件事。

另：手机上还残留 `su 2000` 守护进程与 `/data/adb/service.d/99-yuclipboard.sh` 开机脚本，按需求 15 应删除（`su 0 chmod -x /data/adb/service.d/99-yuclipboard.sh`、`su 0 killall syncboard_daemon`）。

---

## 7. 建议的实施顺序（里程碑）

1. **M1 单引擎回归**（半天）：App 引擎为唯一引擎；删除守护进程/开机脚本/clip.txt；验证局域网文字双向。
2. **M2 图片互传**（1 天）：模块 `clipuri` + `ClipProvider` 私有目录 + `grantUriPermissions`；验证「电脑→手机」与「手机→电脑」双向，QQ 长按可粘贴、微信可弹出图片发送窗口。
3. **M3 锁屏与截图**：锁屏暂存 + 解锁重放；截图自动复制（注意截图本身来自 MediaStore，可直接 `setMediaUri`，或复制到私有目录）。
4. **M4 多电脑**：局域网多台电脑同时同步、云端多台电脑分别推送（服务端 `pc_devices` 已支持广播）。
5. **M5 云端收尾**：通知常驻上报、历史验证码高亮/一键复制、邮件免打扰、应用内检查更新（服务器加 `/v1/update` 或在 status 页给版本号）。
6. **M6 发布**：`assembleRelease` + NSIS 包；更新 `docs/HANDOFF.md` 与 `E:\aliyun\PROJECT-HANDOFF.md`（服务器改动同步到阿里云项目说明）。

---

## 8. 验收清单（真机）

- [ ] 手机复制文字 → 电脑剪贴板 ≤3 s（局域网）。
- [ ] 电脑复制文字 → 手机剪贴板（解锁状态）。
- [ ] 电脑复制图片 → 手机，QQ 长按「粘贴」可发送；微信长按「粘贴」弹出发送窗口。
- [ ] 手机复制/截图 → 电脑剪贴板图片。
- [ ] 锁屏时电脑发来文字/图片 → 解锁后自动写入。
- [ ] 手机短信验证码 → 电脑通知 + 电脑剪贴板是验证码（云端）。
- [ ] 微信通知 → 电脑通知，剪贴板不变。
- [ ] QQ 邮件 → 电脑/手机各一条通知；验证码写电脑剪贴板。
- [ ] 断网/移动网络 → WSS 重连 ≤5 s，离线通知补发。
- [ ] 多台电脑同时在线，互不冲突。
- [ ] 中继收到图片 → 回 `text_only`，客户端提示「仅局域网」。
- [ ] 历史页：摘要、验证码高亮复制、按留存消失、手动清空。
- [ ] 回归：`/`、`/admin`、`/cover-api/health`、`/relay/` 正常。

---

## 9. 关键约束（别违反）

- 不擅自改协议、不擅自加依赖；提交前 `cargo fmt`（桌面/服务器）、Kotlin 跟随现有结构。
- 服务器改动先说明回滚方式；nginx 改动先备份并 `nginx -t`。
- 日志脱敏：不打印正文与授权码。
- 服务器内存 < 256 MB；桌面常驻增量 < 10 MB。
- 不推送 GitHub（用户要求）；服务器变更同步到 `E:\aliyun\PROJECT-HANDOFF.md`。
- 密钥/授权码不进仓库。

---

## 10. 2026-12-03 当前实现（后续 AI 以本节为准）

- 同步引擎已真正运行在 `com.android.systemui`；App 不再启动 `LsposedSyncService`，App 进程关闭或 force-stop 后引擎仍工作。
- SystemUI 日志：`/data/user_de/0/com.android.systemui/files/yuclipboard.log`；引擎日志：同目录 `daemon.log`；模块配置：`engine.json`。
- LSPosed 作用域：`com.android.systemui`、`system`、`com.android.providers.telephony`。
- 通知由 SystemUI 的 `NotificationListenerService$NotificationListenerWrapper` 截获；短信由 telephony Provider 的 `insert` 截获。
- 云端已绑定时，短信/通知只走服务器 AI/规则摘要再扇出所有电脑，不再同时发一份局域网原始通知，避免桌面双 toast。
- 手机通知事件先写 `files/notif-outbox/` 持久队列，再签名上传；失败每 30 秒重试，成功后删除。
- Android/Windows 检查更新已切到自有 `/v1/update`；没有发布清单时返回 `version=null`，不会访问 GitHub。
- DeepSeek Key 可在 Android/Windows 云端设置中填写；HTTPS 签名请求写入服务器 SQLite，客户端只显示 `ai_key_set`，不回显明文。AI 调用优先使用数据库 Key，再回退 `DEEPSEEK_API_KEY` 环境变量。
- 锁屏写入按顺序暂存，解锁后重放并回读；已验证连续两条最终为最后一条。
- 截图直接复用原 MediaStore URI，不再额外生成 `yuclip-clipboard.jpg`。电脑发来的图片写入 `Pictures/YuClipboard/` 的 JPEG MediaStore 项。
- App 首页显示最近同步时间和局域网/云端通道；云端状态不再提供会停掉业务的 `cloudEnabled` 开关。
- Windows 0.6.2 补齐 PC↔PC 局域网自动建链：配对时交换实际监听端口，保存后可自动重连；剪贴板和文件都复用同一条加密会话。云端绑定只负责手机通知摘要，不代表电脑之间会自动同步。
- Windows 0.6.2 修复局域网发现探测：未配对的扫描请求原先被会话握手当成未知设备拒绝，导致自动发现和「手动扫描本网段」都看不到在线电脑；现在只回一个不含密钥的存活确认，配对仍需 6 位码确认。
- `android/root/yugan_adb/` 是手机 Magisk `yugan_adb` 模块的来源。4.0 起不再绑定 `Yugan_5G`，开机后持续保证 `service.adb.tcp.port=5555` 且 `adbd` 运行，因此换 Wi-Fi、手机热点和电脑热点都能使用；ADB 只服务投屏和故障恢复，剪贴板、文件、短信与通知主链路不依赖它。
- Windows 0.6.3 的局域网发现改为枚举全部 IPv4 局域网接口，并对每个接口广播；手动扫描会去重多个物理/虚拟网卡的 `/24`。新增只读 `lan_diagnostics`，显示接口、监听端口、在线设备、自探测与排查提示，不改变现有配对、会话、剪贴板、文件或云端接口。
- Windows 0.6.4 新增 `audio_status` / `audio_set` 和 `audioState` 事件：枚举 WASAPI 输出/输入设备，管理默认设备、音量和静音；专用 MTA 线程监听 `IMMNotificationClient` 的插拔、状态、属性和默认设备变化，合并突发通知后推送完整状态。实时音频流与虚拟驱动不在本阶段。
- Windows 0.6.5 收口音频 UI：只展示在线设备；`audio_status` 单飞并合并刷新、`audio_set` 串行执行，`audioState` 按 revision 丢弃旧快照；音量 150 ms 防抖，拖动/下拉交互期间后台状态只更新不重绘，窗口失焦会释放全部交互锁。
- Windows 0.6.6 降低常驻 UI 开销：音频面板改为点击刷新才初始化 WASAPI 和通知线程；剪贴板历史轮询从 4 秒改为 15 秒且内容指纹不变时跳过 DOM 重建；云端状态轮询改为 60 秒，服务器设置最多 5 分钟刷新一次，并通过异步阻塞任务查询。
- 0.6.7 修复 Explorer“发送到手机”链路：默认接收目录改为公共 `Download/SyncBoard` 并迁移旧 SystemUI 私有目录文件；文件完成在后台也发系统通知，前台不再重复 Toast；Explorer 入口只选择已在线 Android 手机，不再误发给其他电脑。
- 0.6.8 新增电脑截图自动相册：Windows 监听 `Pictures/Screenshots`（含 OneDrive），新截图通过文件消息的可选 `album=SyncBoard` 标记发送；Android 用 MediaStore 写入 `Pictures/SyncBoard`，QQ/微信相册可直接选择，手机“图片保留”控制 1/3/7/30 天或永久清理。普通文件仍进 `Download/SyncBoard`。
- Windows 0.6.9 去除剩余的主界面周期轮询：ClipSync 在历史变化时主动发 `clipHistory`，云端状态由连接/推送事件触发；手机状态巡检仍保留为 30 秒。
- Windows 0.6.10 新增持久发送队列 `send-queue.json`：设备离线时 Explorer/文件选择器会把发送任务持久化，重连后自动补发；传输完成才删除，断线或失败重新排队，应用重启会把 in-flight 任务恢复为 queued。
- 0.6.11 统一电脑图片相册：删除旧 `Pictures/YuClipboard` 来源，电脑剪贴板图片和截图都只写 `Pictures/SyncBoard`；启动时清理旧 YuClipboard MediaStore 行，避免两个文件夹重复和混乱。
- 0.6.12 文件传输增加可选断点续传：PC offer 带稳定 `resume` 键，Android 保留 `.part` 并在 `file.accept.have` 回报已有字节；PC 从偏移续传并校验完整 SHA-256。新发送全部先进入持久离线队列，完成才移除；旧客户端忽略新字段。
- Android 0.6.13 对 `Pictures/SyncBoard` 做跨入口像素去重：截图文件和剪贴板图片即使编码不同，只要尺寸+像素一致就只保留一条；启动时扫描并清理旧版重复项。立即清理仍会删除整个 SyncBoard 相册与私有图片缓存。
- 桌面「添加设备」新增独立「附近电脑」面板，Windows 对端按电脑显示，不再被当成手机；设备行可直接发送文件到指定电脑。
- QQ 邮件免打扰已实现并部署，默认 22:00–08:00；静默时仍保存历史，不推送、不自动写验证码。服务器备份：部署时 `clip-server.bak-*`。
- QQ 的系统原生图片粘贴在此 HyperOS 上即使使用系统相册原生复制也无法发送，微信正常；已挂起，不要再用修改 URI 的方式反复试。
- 当前仍有未完成：两台电脑实机多端回归、release 签名与发布文件、内部广播鉴权。DeepSeek Key 已提供设置入口，等待用户填写并做真机 AI 验收。
