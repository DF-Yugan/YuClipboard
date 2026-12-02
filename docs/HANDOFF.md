# YuClipboard 交接文档（给下一个 AI / 新会话）

> 写于 2026-12-02 15:55（Asia/Shanghai）。
> 一句话现状：**fork 的 SyncBoard 已经能编译、电脑端能打开、安卓端 LSPosed 模块已装好，但手机和电脑还没配对成功（连接不上），这是唯一卡点。**

---

## 1. 产品目标与范围（用户已确认，不要再重问）

一个自用的 Windows ↔ Android 局域网优先同步工具，项目名 **YuClipboard**。

五项功能：
1. **剪贴板文字双向同步**（核心）
2. **图片双向同步**
3. **文件互传 + 双端文件管理**（电脑拖到手机、手机分享到电脑指定目录）
4. **验证码**：手机收到短信/通知验证码 → 自动复制到手机剪贴板，并同步到电脑
5. **通知转发**：手机通知 → 电脑弹 Windows 通知（**只弹窗，绝不写入剪贴板**）
6. （规划中）**邮件**：邮箱验证码/重要邮件 → 通知 + 摘要，服务端 IMAP 代收 + AI 提取

硬约束（都是用户明确定的，改动前先确认）：
- v1 **只做 Windows + Android**，不做 iOS/macOS/Linux
- v1 **只支持 LSPosed 档**（用户手机是 root + LSPosed）。不做 Shizuku、不做 adb 守护进程、不做免 root 方案
- **文件/图片只在局域网直连**，跨网不同步，不排队、不重试、不提供任何云端文件入口（ADR-0014）
- 服务器流量有限（阿里云 2C2G、100Mbps、无 Docker），**云中继只做控制面**（配对/信令/小文本），大文件不经过服务器（ADR-0013）
- 通知内容**不得**进剪贴板（ADR-0011 硬约束）
- 仓库私有：`github.com/DF-Yugan/YuClipboard`

## 2. 选型结论（为什么是现在这个架构）

曾评估从零写（M1 已跑通自研 Rust 协议，见分支 `lab/m1-selfbuild`）与 fork 现成项目，最终 **fork `copylee711/SyncBoard` v0.4.3（MIT）**，理由：
- 它是唯一同时具备：Tauri 2 + Rust core 桌面、Kotlin Compose 安卓、双栏文件管理、扫码配对、E2E 加密、通知转发、验证码→电脑剪贴板、中文界面、单 exe 轻量
- MIT 许可，可自由修改（对比 SyncClipboard 的 C#/RN/Xposed 三仓库、UniClipboard 的 AGPL、ClipCascade 的 GPL-3）
- 缺口：云中继、邮件、可选 LSPosed 源 → 由我们补

原项目架构（上游）是：**PC 是服务端（TCP 53317）+ 手机是客户端**；手机端原来靠 PC 通过 adb 启动一个 shell(uid 2000) 守护进程来读剪贴板。我们把它改成 **LSPosed 模块注入 `com.android.systemui`**，引擎跑在 App 自己的前台服务里。

### 组件与数据流

```
┌──────────── Windows (Tauri 2 / Rust) ────────────┐        ┌──────── Android (Kotlin/Compose) ────────┐
│ UI (WebView + 原生托盘/文件管理器)                │        │ MainActivity (Compose UI)                 │
│ desktop/core: Engine (tokio TCP server :53317)    │◄──────►│ LsposedSyncService (前台服务)              │
│  ├ pair / hello / sync 协议、psm 会话              │  局域网 │  ├ Engine (Kotlin, 主动连 PC:53317)        │
│  ├ 剪贴板监听 (Windows API) + 回环抑制             │  TCP   │  ├ IpcServer (授权本 App uid)              │
│  ├ 文件收发 / 历史 / 通知 / 验证码                 │        │  └ ClipboardBridge(external=true)          │
│  └ UDP 53317 发现                                 │        │ LSPosed Module (注入 SystemUI)             │
└──────────────────────────────────────────────────┘        │  └ 监听剪贴板 → LocalSocket "app.syncboard.clip"
                                                              │     → ClipPipe → ClipboardBridge → Engine
                                                              └──────────────────────────────────────────┘
```

- 协议：JSON 明文帧（`u32 len + payload`），配对 P-256 ECDH + 6 位码/二维码 token，会话 HKDF + AES-256-GCM。
- 配对方式两条：① 手机扫电脑「用手机 App 直接配对」页的 `syncboard://pair?...` 二维码；② 手机手动输入电脑 IP → `pairCode` 6 位码确认（电脑可设 `YUCLIP_AUTO_ACCEPT_PAIR=1` 自动接受）。
- 上游把「扫码连接」页做成 adb 无线调试二维码（`WIFI:T:ADB;...`），**在跨网段局域网里 mDNS 不通，不要再用那条路**。

## 3. 当前实现状态

| 模块 | 状态 |
|---|---|
| 仓库/文档 | ✅ 已建私有库并推送；docs 齐全 |
| 桌面端构建 | ✅ `desktop/target/debug/syncboard.exe` 可跑（Tauri 2.12.4） |
| 桌面端 UI | ✅ 能打开；新增「用手机 App 直接配对」页（`app` tab，`pairing_qr`） |
| PC 引擎 | ✅ 监听 0.0.0.0:53317，日志 `%APPDATA%\SyncBoard\app.log` |
| 安卓构建 | ✅ `assembleDebug` 成功（APK ≈42MB，`android/app/build/outputs/apk/debug/app-debug.apk`） |
| 安卓安装 | ✅ 已装到手机（无线 adb，`192.168.31.182:5555`） |
| App 内引擎 | ✅ 前台服务起来了：`bridge.log` 有 `engine started in-app, port 53317` |
| LSPosed 模块 | ⚠️ 代码/清单/`assets` 齐全；用户在 LSPosed 2.2.2 里说已启用，但**是否真正注入、`clip.log` 是否出现，未验证** |
| 配对/连接 | ❌ **卡在这里**：电脑端日志没有任何 `[pair] request`、`[peer] connected`；手机端配置里没有配对成功的 PC |
| 图片/文件/验证码/通知 | ⏳ 未测（依赖连接先打通） |
| 云中继/邮件 | ⏳ 未开始（规划已完成） |

## 4. 当前卡点：手机连不上电脑（唯一阻塞）

已排查并排除的：
- 电脑引擎在监听：`netstat -ano | findstr 53317` → `0.0.0.0:53317 LISTENING`
- Windows 防火墙三个 profile 全 **OFF**，且已加规则 `SyncBoard 53317 TCP`
- 两台机器网络：PC `192.168.0.121`（只有以太网），手机 `192.168.31.182`（Wi-Fi `Yugan_5G`，**不同 /24，经路由器路由**）；早先测过手机→PC `nc 192.168.0.121 53317` 返回 0、双向 ping 通
- 电脑日志 `%APPDATA%\SyncBoard\app.log` 里 **0 条配对/连接记录** → 手机端的 TCP 连接根本没有到达 PC（或手机端 `pairCode` 没发出去）

最可能的三个原因（按概率）：
1. **手机 App 侧没触发**：App 没在前台/服务被杀/UI 的 `pairCode` 命令没送到引擎（App→IpcServer→Engine 这条本地链路没验证过）
2. **跨网段路由**：`192.168.31.x` 到 `192.168.0.x` 可能是双层 NAT；手机 Wi-Fi 若是「5G/6G 访客网络或 AP 隔离」，单向能 ping 不代表 TCP 通
3. **配对流程本身**：`pairCode` 需要电脑端 130 秒内确认；若 `YUCLIP_AUTO_ACCEPT_PAIR` 没在运行进程的环境里，UI 会弹配对请求——但用户可能没看到

### 给下一个 AI 的第一优先级动作

1. 先拿到**稳定的手机调试通道**：优先 USB 线（`adb devices`），无线 adb 极易掉线。手机是 Redmi K80 Pro / Android 17 / HyperOS，root（KernelSU）+ LSPosed 2.2.2（API 102）。
2. 在手机 shell 里直接测：`nc -z 192.168.0.121 53317`（或 `ping`）。若不通，让手机与电脑接到**同一台路由器的同一网段**（最简单：电脑连 `Yugan_5G` 的 Wi-Fi，或手机连电脑热点），这是最省事的路。
3. 确认手机端引擎活着：`adb shell dumpsys activity services app.syncboard | grep LsposedSyncService`，`adb shell su 0 cat /data/data/app.syncboard/files/bridge.log`。
4. 触发配对：电脑先以 `YUCLIP_AUTO_ACCEPT_PAIR=1 YUCLIP_PRINT_PAIR_URI=1` 启动，手机 App 手动输入电脑 IP → 连接；同时 `tail -f %APPDATA%\SyncBoard\app.log`，看是否出现 `[pair] request`。
5. 模块验证：手机复制一段文字，看电脑剪贴板；或看 `files/clip.log` 是否出现（模块→ClipPipe→App 的链路）。

## 5. 环境、路径、坑（重要，能省几小时）

### 本机
- 工作区：`E:\Vibe Coding\clipbridge`（git 仓库，remote 走 SSH-over-443）
- 桌面构建：`cd desktop && cargo build`（约 5 分钟）；产物 `desktop/target/debug/syncboard.exe`
- 桌面 UI 源码：`desktop/app/ui/index.html`、`app.js`
- 桌面引擎/协议：`desktop/core/src/{engine.rs,client.rs,crypto.rs,sync.rs,store.rs}`
- 安卓源码：`android/app/src/main/java/app/syncboard/`
  - 引擎：`daemon/Engine.kt`（~1100 行，配对/连接/同步都在这里）
  - IPC：`ipc/IpcServer.kt`、`ipc/ClipPipe.kt`、`ipc/LsposedSyncService.kt`
  - 剪贴板抽象：`daemon/ClipboardBridge.kt`（已加 `external` 模式）
  - 模块：`xposed/Module.kt`（入口由 `assets/xposed_init` 指定）
- SDK：`E:\Android\Sdk`（platform-tools 37.0.3 / platforms;android-36 / build-tools 36.0.0）
- Gradle：`GRADLE_USER_HOME=E:/gradle-home`，wrapper 指向本地 `file:///E:/gradle-home/dist/gradle-9.5.0-bin.zip`；代理配置在 `E:/gradle-home/gradle.properties`（127.0.0.1:7897，不需要时注释）
- 构建命令：`cd android && export GRADLE_USER_HOME=E:/gradle-home ANDROID_HOME='E:\Android\Sdk' && ./gradlew --no-configuration-cache -q assembleDebug`
- **坑 1**：git HTTPS 走 schannel 必挂（`SEC_E_NO_CREDENTIALS`），只能用 SSH：`git config core.sshCommand "ssh -p 443 -i 'E:/Vibe Coding/clipbridge/_ops/ssh/id_ed25519_clipbridge' -o BatchMode=yes -o StrictHostKeyChecking=no"`；push 偶发超时，重试 2–4 次
- **坑 2**：DSH 每条命令会回收子进程树，adb server 会被杀 → **start-server/connect/install 必须写在同一条命令里**，用 `adb -P 5038`
- **坑 3**：`E:\Vibe Coding` 曾带 Low 完整性标签，导致从这里启动的 exe 无法写 `%APPDATA%`、WebView2 建窗失败（报错伪装成「端口 53317 被占用」）。已用 `icacls "E:\Vibe Coding" /setintegritylevel "(OI)(CI)M"` 修复；若以后再出现「拒绝访问」先查 `icacls <exe>`
- **坑 4**：WebView2 数据目录必须显式指向可写目录（已在 `main.rs` 用 `data_directory()` 修）
- 电脑 IP：`192.168.0.121`（Realtek 以太网）；另有 Radmin VPN `26.164.35.124`、VMnet `192.168.110.1/245.1`——配对 QR 会把这些都列进 hosts，跨网段时优先 IP 会失败，可只留 `192.168.0.121`

### 服务器（暂未使用，云中继 M3' 时用）
- 阿里云 8.159.140.16（华东2上海，2vCPU/2G/40G，100Mbps，Ubuntu 26.04，**无 Docker**，nginx+certbot 已装，80/443 已占用，8091–8093 为既有服务）
- 登录：`ssh -i <拷到临时目录的 E:\Aliyun\aliyun_sh> dev@8.159.140.16`（`-o BatchMode=yes`；运维规则见 `E:\Aliyun\AGENTS.md`、`PROJECT-HANDOFF.md`）
- 规划：新服务用 127.0.0.1:8094（relay）+ 8095（mail-worker），systemd + SQLite，Caddy/Docker 都不装（见 `docs/deploy.md`）
- 域名：`df-yugan.online`（已备案），子域 `relay/api/status` 未占用；**DNS 与控制台需要用户去点**（清单见 `docs/console-setup.md`）

## 6. 未提交/未推送的改动（下一个 AI 先看）

```
 M android/app/build.gradle.kts                  # 加了 debug { isDebuggable = false }（实验：验证 LSPosed 是否因 debuggable 不识别模块；未重新构建）
 M android/app/src/main/AndroidManifest.xml      # LsposedSyncService + xposed meta-data
 M android/app/src/main/java/app/syncboard/daemon/ClipboardBridge.kt
 M android/app/src/main/java/app/syncboard/ipc/ClipPipe.kt
 M android/app/src/main/java/app/syncboard/ipc/LsposedSyncService.kt
?? android/app/src/main/assets/xposed_scope
```
上一个提交是 `170b495 feat(android): LSPosed SystemUI clipboard bridge + app tab QR pairing`（**未 push**）。

## 7. 文档索引

- `docs/vision.md`：产品愿景、用户故事、A/B/C 能力档、非目标、成功标准
- `docs/architecture.md`：端侧职责、连接竞速、安全、降级
- `docs/research.md`：生态对比（SyncClipboard / SyncBoard / Sefirah / LocalSend / UniClipboard…）
- `docs/decisions.md`：ADR-0001 ~ 0016（含 fork、LSPosed-only、只走局域网、通知不进剪贴板等）
- `docs/roadmap.md`：M1'~M5' 里程碑
- `docs/deploy.md` / `docs/console-setup.md`：服务器与阿里云控制台步骤
- `docs/email.md`：邮件功能设计
- `docs/protocol-syncboard.md`：上游协议参考（我们的实现以此为准）
- `docs/reference/`：原构想、M1 协议、上游 LICENSE/README 存档

## 8. 建议的后续顺序

1. **打通连接 + 文字双向**（P0，当前）
2. 验证 LSPosed 模块真在注入（手机→电脑方向靠它；看 `clip.log`、LSPosed 管理器模块页、`logcat | grep LSPosed`）
3. 图片 / 文件（仅局域网，注意分片与 SAF 性能）
4. 验证码（通知监听 + 正则，参考 `third_party/otphelper`）
5. 通知转发（只弹窗）
6. 云中继（M3'）与邮件（M4'）——需要用户先配好 DNS 与控制台
7. 打包发布（Windows 安装包 + APK 签名）

## 9. 与用户协作注意

- 用户中文沟通，要求**直接动手、少问**，但对「产品取舍」要问清楚（尤其涉及联网/隐私/范围）
- 用户明确反对：C 盘存放产物、无必要的云中转、通知写剪贴板、adb 守护进程方案
- 交付前先自测（构建 + 至少一条端到端），不要只说“应该可以”

## 10. 云端中继落地状态（2026-12-02，P1–P5 已完成）

代码在 `server/`（Rust/axum，独立 crate，不在 desktop workspace 里），部署见 `E:\Aliyun\PROJECT-HANDOFF.md` 第 0.5 节。

| 阶段 | 状态 | 关键点 |
| --- | --- | --- |
| P1 | ✅ 已部署 | 127.0.0.1:8094 + systemd + nginx 三子域 + 证书；`/healthz`、状态页（6 位轮换码）、`/v1/enroll`、Ed25519 签名 + nonce 防重放 |
| P2 | ✅ 已跑通 | 通知 → 摘要 → 落库 → WSS 推电脑；`verification` 才写剪贴板；历史/留存/手动清理；离线队列 500 条/7 天 + ack；`clip.image` → `text_only` |
| P3 | ✅ 已跑通 | IMAP IDLE 收 QQ 邮箱（授权码由客户端 `/v1/mail/test` 写入 SQLite）；重启后按 `mail_seen` 补推；首个基线把历史未读标已读、不推 |
| P4 | ✅ 桌面已实现 | 组播 224.0.0.171:53319 按需发现 + TCP hello 探测 + 手动 /24 扫描；电脑↔电脑 6 位码配对（`pair_code_full` + `adopt_peer`）；安卓沿用 53317 广播探测 |
| P5 | ✅ 已完成 | 0.5.0 桌面/安卓安装包可装；真机验收见下表；文档+ADR 已更新 |

测试入口：`server/scripts/smoke2.py`（域名全链路）、`e2e_desktop.py`（给本机灌 cloud 设置）、`e2e_push.py`、`e2e_mail.py`、`e2e_phone.py`。
桌面：`cargo test -p syncboard-core`（含 `tests/lan_pair.rs` 电脑↔电脑配对、`discovery.rs` 组播单测）。

**收尾修复（0.5.0）**：保留期扫描改为启动即扫 + 每小时；WS 重连不再被旧连接误删（hub 用 `same_channel` 校验），离线队列在 `ready` 之后回放；手机重连退避上限 60s→8s。

**真机验收（2026-12-02）**：
| 项目 | 结果 | 证据 |
| --- | --- | --- |
| 验证码 → 电脑通知 + 剪贴板 | ✅ 4s | `[cloud] push app=短信 category=verification` + `[cloud] code copied to clipboard`，`Get-Clipboard` = 验证码 |
| 微信/QQ/抖音通知 → 电脑通知，剪贴板不变 | ✅ | 三条 `[cloud] push … category=notification`，剪贴板哨兵未变 |
| QQ 邮件 → 电脑+手机通知，验证码写两端 | ⚠️ ~1–12s | 服务端 `mail notification pushed`；电脑剪贴板=验证码；手机侧 HyperOS 会丢掉后台 `setPrimaryClip`（模块 `op=clip` 返回 ok 但回读为空），已加通知「复制验证码」按钮（前台 Activity 写入），自动写剪贴板仅部分状态生效 |
| 断网/重启后 WSS 重连 + 离线补发 | ✅ 2.3s | 重启 `clip-server` 后 2.3s 重连；离线邮件重连后补发、`offline` 表清零 |
| 历史/留存/清理 | ✅ | 保留期扫描 `retention sweep removed=3`；`/v1/history/clear` 后为 0；DB 无正文字段 |
| `clip.image` → `text_only` | ✅ | smoke2 全绿 |
| 回归 / /admin /cover-api/health /relay/ | ✅ 200 | 线上 urllib 检查 |

**已知偏离**：邮件授权码/DeepSeek key 存 SQLite 而非 `/etc`（ADR-0023）；手机验证码剪贴板写入依赖 LSPosed 模块（ADR-0026），升级 APK 后需重启 SystemUI/手机让模块重新注入；HyperOS 17 对**非前台**进程的 `setPrimaryClip` 会静默丢弃（模块 `op=clip` 能返回 `{"ok":true}`，但 `op=clipread` 回读为空，连 SystemUI 自己后台读也被拦），因此通知里给了「复制验证码」行动按钮（点击 → 透明 `CopyCodeActivity` 前台写入），自动写仅在部分状态下生效；桌面启动若从仓库目录直接运行会因沙箱拒绝写 `%APPDATA%\SyncBoard` 而退出，用安装后的 exe 或拷到临时目录运行（历史问题，非本次引入）；DeepSeek key 未配置时走正则兜底。
