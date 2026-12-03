# 决策记录（ADR）

只记录「为什么」和「被否掉的方案」，细节散落在 architecture / protocol。

## ADR-0001 不自研传输层，按现成方案对标

- 决策：局域网发现、分块、断点续传、加密，全部按 LocalSend / SyncBoard 的成熟做法实现，不发明新协议语义。
- 理由：传输层不是差异化，投入大、坑多（NAT、AP 隔离、大文件内存）。
- 否决：直接依赖 LocalSend 做文件传输（它是独立应用，嵌入成本高）；用 WebRTC 打洞（Windows 端复杂、收益低，MVP 不需要）。

## ADR-0002 Android 采集点选 SystemUI，而非 system_server

- 决策：LSPosed 模块作用域 `com.android.systemui`；仅在必要时对 system_server 加「只读白名单」补丁（S1）。
- 理由：syncclipboard-xposed 已证明 SystemUI 可行；SystemUI 崩溃会自动重启，不软重启系统；业务逻辑可留在 App 进程，便于热更新。
- 否决：把网络/解析/落盘放进 system_server（崩溃 = 开机循环，难调试）。

## ADR-0003 局域网优先 + 云中继兜底，并发竞速

- 决策：事件发生时，LAN 直连与云中继同时尝试，先到先用；大文件只走 LAN。
- 理由：只「先试 LAN 再退云」会让异地用户白等一个超时；双发文本成本几乎为零（几十字节）。
- 否决：纯 P2P 打洞（跨网成功率不稳定，需 STUN/TURN 运维）；纯云中继（大文件带宽成本不可接受）。

## ADR-0004 能力分三档，同一套代码自动降级

- 决策：A) LSPosed；B) Shizuku；C) 手动。事件源抽象成接口。
- 理由：安装门槛直接决定可用人群；「电脑→手机」本来就不需要特权，不该被整体拖成「必须 root」。
- 否决：只做 root 版（用户面太窄）；只做普通版（手机→电脑无法自动化）。

## ADR-0005 许可证策略：借鉴思路，不复制 copyleft 代码

- 决策：仅参考 GPL/AGPL 项目（ClipCascade、UniClipboard）的设计；MIT/Apache-2.0 代码可复用并保留声明。本项目 MIT。
- 理由：避免衍生作品义务与后续商业化限制。

## ADR-0006 私有内容默认不同步

- 决策：`EXTRA_IS_SENSITIVE` 命中默认不发送、不入历史；验证码原文不落库。
- 理由：剪贴板是密码、验证码、身份证的高频载体，泄露代价高于功能价值。

## ADR-0007（待定）桌面技术栈

- 候选：Tauri/Rust（内存 3–15 MB，单文件小）vs .NET/Avalonia/WinUI（60–150 MB，WinUI 集成好）。
- 倾向：Tauri，理由是与 README 的资源预算一致；但需评估全局热键、托盘、剪贴板图片在 Tauri 下的成熟度。
- 状态：**未决**，等原型验证后再定。

## ADR-0008（已定）云中继形态

- 决策：阿里云上海 ECS（8.159.140.16）单机、**不装 Docker**：nginx（已装）反代 + systemd 托管 relay/mail-worker，SQLite 存储；域名 `*.df-yugan.online`；v1 必做。
- 理由：已有备案域名与服务器；自建可控、成本低；中继零知识。
- 否决：Serverless（长连接不友好、国内计费复杂）。

## ADR-0009 邮件由服务端代收

- 决策：IMAP IDLE 常驻服务端（mail-worker），手机/电脑只收摘要；凭据存服务端（AES-256-GCM + KEK 于环境变量/云 KMS）。
- 理由：手机离线也能收到；凭据只维护一处；两端设置页共享同一配置。
- 代价：服务端可见邮件正文（摘要化处理、日志脱敏、可删除）。
- 否决：端侧各自 IMAP（多端抢连接、授权码多份、手机耗电）。
- 备选（二期）：PC 代收模式，服务端只做转发。

## ADR-0010 AI 走 OpenAI 兼容 API

- 决策：统一 `POST /v1/chat/completions`，JSON 输出；DeepSeek/MiMo 等可切换；规则优先、AI 兜底。
- 理由：MailAssist 已验证同一形态；厂商可替换；成本可控。
- 约束：默认只发正文截断（4000 字），可关闭 AI；每账号每日配额。

## ADR-0011 通知先全量后收敛（仅弹窗，不写剪贴板）

- 决策：首次全量同步所有 App 通知，并记录 App 白名单；用户可对单个 App 关闭，之后不再推送。
- **硬约束**：`notify.push` 只用于在目标端弹通知（电脑用 Windows Toast，手机用状态栏），**任何通知文本都不得自动写入剪贴板**；验证码是独立通道（`otp.code`），是否进剪贴板由该通道自己的策略决定。
- 用户可点通知上的「复制验证码」按钮（电脑端执行），这属于用户显式动作，不算自动写入。
- 理由：不用预先配置就能用；关闭动作发生在「被烦到之后」，符合直觉。
- 约束：Android 15 敏感通知需 appops；同步内容不含图片，除非用户开启。

## ADR-0012 子域命名（已确认）

- 决策：`relay.df-yugan.online`（WSS）、`api.df-yugan.online`（与 relay 同进程）、`status.df-yugan.online`；v1 不启用 `blob`（ADR-0014）。
- 依据：用户确认这些子域均未占用；主域名已备案，指向同一台 ECS 无需再备案。


## ADR-0013（已定）服务器只做控制面，不中转媒体字节

- 背景：ECS 带宽 100 Mbps 已确认，但**公网流量按量计费且有限**，长连接中继若转发图片/文件会迅速烧流量。
- 决策：服务器只承载控制面——信令、在线状态、离线队列（文本 ≤1 MiB/条，≤50 条）、设置同步、邮件轮询与 AI 摘要。
- 媒体/文件：**仅同一局域网直连**；跨网直接返回 `transfer.unavailable(not-on-lan)`，不排队、不重试、不经服务器（ADR-0014）。
- 结果：服务器月流量取决于文本与信令（MB 级），与文件大小无关；OSS 流量单独计费、可控。

## ADR-0014（已定）文件/图片仅局域网，跨网不同步

- 背景：用户明确「文件图片只需局域网内互传，公网无需同步」；服务器流量要省，且不希望保留手动云暂存入口。
- 决策：
  1. `file.*` 与 `clip.image` 的二进制只走 LAN 直连（TCP 53317 / mDNS 发现）；
  2. 不在同一局域网时，接收端立刻回 `transfer.unavailable{reason:"not-on-lan"}`，UI 提示「不在同一局域网，文件未发送」，不等待、不重试；
  3. v1 **不建 OSS、不设云暂存入口**；relay 不转发任何文件字节；
  4. 打洞（WebRTC/QUIC + STUN/TURN）留作 v2 评估，需真实使用数据再决定。
- 否决：TURN 兜底（需要服务器转发全部字节，与「省流量」冲突）；OSS 手动入口（用户明确不需要）。
- 影响：M3 文件功能只依赖局域网协议；控制台配置从 4 个子域减为 3 个，部署更简单。

## ADR-0015（已定）基于 SyncBoard 的 MIT fork，而非从零实现

裁决：产品骨架采用 fork 自 `copylee711/syncboard` v0.4.3（MIT），保留上游历史以便后续 rebase；
自研 M1 传输原型归档在 `lab/m1-selfbuild` 分支与 `docs/reference/protocol-v0-m1.md`。

理由：
- 上游已实现文字/图片双向剪贴板、双栏文件管理、验证码同步、通知转发、扫码配对、E2E 加密，
  与需求重合度约 70%，且技术栈（Tauri 2 + Rust + Kotlin Compose）与本项目选型一致。
- 从零重写需 6–8 周，且重复解决 Android 后台剪贴板、ADB 唤醒、文件队列等已被验证的问题。
- MIT 允许修改与闭源分发，仅需保留版权与许可声明。

代价与缓解：
- 需读懂约 1.2 万行代码；改动尽量集中在 `ext/` 新模块与少量 patch，保留 `upstream` remote 定期合并。
- 单人项目、版本年轻；发布前做真机回归，关键改动写测试。
- 保留上游 `LICENSE` 版权行，`docs/reference/` 存档上游 README 与协议。

## ADR-0016（已定）v1 手机端只做 LSPosed 档，移除 shell 守护进程

裁决：手机端删除上游的 shell(uid 2000) 守护进程、adb 拉起/唤醒/恢复链路，
改为 LSPosed 模块注入 `com.android.systemui` 提供剪贴板事件与写入，App 以前台服务承载同步引擎。

理由：
- 目标用户（作者本人）设备已 root 且常驻 LSPosed，无需兼容无 root 设备。
- 省掉 adb 授权、每机绑定、重启唤醒、守护进程白名单等大量兼容代码与故障面。
- 系统级读取稳定，不受 Android 10+ 后台限制与厂商杀后台影响。

代价：
- 仅服务已 root + LSPosed 用户，不面向大众；README 明示。
- 需跟随 LSPosed API 与 SystemUI 版本适配；模块异常必须只记日志、不崩溃。
- App 需前台服务保活（低优先级通知），与原「无通知栏」目标不同，属可接受取舍。

后续：Shizuku / 免 root 适配留作 v2，不在 v1 范围。

## ADR-0017（已定）引擎迁入 SystemUI，App 只在打开时做 UI

裁决：同步引擎（剪贴板、发现、连接、短信/通知上报、文件接收）全部跑在注入的
`com.android.systemui` 进程内；App 进程只在用户打开界面时工作（选文件、拖拽、设置、看状态），
不再承担前台服务保活。

理由：
- 需求要求"不打开 App 时只保留剪贴板/短信/通知"，App 进程不应常驻。
- SystemUI 进程常驻、开机即起，天然免前台服务、免后台限制、免厂商杀后台。
- 上游参考 `syncclipboard-xposed` 已验证该形态（引擎在 SystemUI，App 仅 UI）。

代价：
- SystemUI 崩溃影响面大，引擎所有异常必须吞掉并只写日志，禁止主线程重活。
- SystemUI 进程禁明文 HTTP，需 hook `NetworkSecurityPolicy.isCleartextTrafficPermitted`。
- 配置/日志需落在 SystemUI 可访问的位置（优先 App 私有目录，不可写时用 `/sdcard/Android/data/app.syncboard/files`）。

## ADR-0018（已定）短信/通知的 AI 精简放服务器，且以省 token 为第一约束

裁决：手机只上报原文；服务器调用 OpenAI 兼容接口（默认 DeepSeek `deepseek-chat`）生成一句话摘要，
验证码走正则优先、AI 兜底；摘要长度 ≤40 字。

省 token 措施：
- 正则能判定的（验证码、银行金额、快递单号）不调用 AI；
- 多条合并为一次请求（批量 5–10 条），单条输入截断到 200 字；
- `max_tokens` ≤120，禁用推理型模型，系统提示压缩到 100 字内；
- 相同来源连续通知先去重再送 AI。

## ADR-0019（已定）通知按应用自由选择是否上报

裁决：设置页提供应用清单，用户勾选需要同步通知的 App；默认只选通信类（短信、微信、QQ），
其余不勾选即不上报，从源头控制隐私与 token 消耗。

## ADR-0020（已定）文件不限大小，分块 + 断点续传，仅局域网

裁决：文件传输不设大小上限，采用 256KiB–1MiB 分块、按偏移续传、sha256 校验；
仍只走局域网（ADR-0014）。电脑→手机推送时由 SystemUI 模块直接落盘：
优先以 system uid 写目标目录，失败则用 root 兜底（用户已授权）；开机未首次解锁时无法写 `/sdcard`，属系统限制。

## ADR-0021（已定）手机剪贴板只同步文字；图片/文件一律走手动传输

裁决：手机后台不监听、不同步剪贴板图片，避免 SystemUI 里解码大图与额外内存；
图片与文件统一走 App 打开后的按需传输（ADR-0020）。

## ADR-0022（已定）云中继服务器自建在 8.159.140.16，复用现有 nginx 与证书

裁决：`clip-server`（Rust/axum）监听 `127.0.0.1:8094`，nginx 以 `api.` / `relay.` / `status.df-yugan.online`
三个子域反代，证书复用 `api.df-yugan.online` 的 SAN；8091/8092/8093 与静态站不动。
WS 走 `proxy_http_version 1.1` + Upgrade + 3600s 读超时，部署前 `nginx -t`，备份在 `/root/nginx-backup-clip-*.tgz`。

## ADR-0023（已定）QQ 邮箱授权码与 DeepSeek key 存 SQLite，不进 /etc 环境文件

裁决：客户端 `/v1/mail/test` 与 `/v1/settings` 写入 `settings` 表（`mail_user`/`mail_pass`/`mail_enabled`），
服务器 IMAP 线程每次重连前读库；`/etc/clip-server.env` 只留 `CLIP_SECRET`、`CLIP_BIND`、`CLIP_DB` 等启动必需项。
理由：授权码只能由客户端填写，写 `/etc` 需要 root 且不能热更新。
代价：`mail_pass` 在 `state.db` 里明文（目录 750 clip:clip），文档与设置页已如实说明；接口只写不读、日志不打印。

## ADR-0024（已定）安卓端云中继优先复用现有 53317 广播探测，不强制组播

裁决：安卓「添加电脑」面板用已有的 UDP 广播 `discover`/`here` 找 PC（MIUI 常丢弃组播）；
桌面「添加设备」面板按 §12.4 用组播 `224.0.0.171:53319`（TTL 1，三条 100/400/1000ms 内连发），
收到公告后 TCP `hello` 探测确认才展示。两边都只在面板打开时搜索，关闭即停。
电脑↔电脑配对复用 `pair_code` 路径（6 位码两屏对照，目标端弹确认），配对后 `adopt_peer` 落库。

## ADR-0025（已定）插件式「通知落手机」用显式包名广播

裁决：手机端收到云端 push 后发 `am broadcast -a app.syncboard.CLOUD_NOTIFY -p app.syncboard`，
由 App 内 `CloudNotifyReceiver` 建通知；不带 `-p` 时 MIUI 会吞掉后台广播。
注意 `cmd notification post` 在 MIUI 上从 shell uid 发出的通知不会入库，不能用作跨进程通知通道。

## ADR-0026（已定）手机端写剪贴板必须经 SystemUI 模块

裁决：云端 push 的验证码要落到**手机**剪贴板时，Android 侧不再直接 `setPrimaryClip`：
`Engine.writeClip` 先发 `app.syncboard.DEVICE_REQ`（`op=clip`）给 SystemUI 里的 LSPosed 模块，
由模块（system uid）执行 `ClipboardManager.setPrimaryClip`；只有模块没响应（没装/没挂上）
才回退到本进程写，并在 `daemon.log` 里记 `cloud clip direct`（这种情况下写入会被系统静默拒绝）。

原因：Android 10+ 对后台进程的剪贴板访问一律拒绝，root 起的 `app_process` daemon 和前台服务同样被拒；
只有 SystemUI（system uid）这类系统进程可写。因此该类日志里出现 `via SystemUI` 才是真的写进去了。

## ADR-0027（已定）手机剪贴板回传：SystemUI 轮询写文件，daemon 读文件

现象：P5 之后手机上复制的普通文字不再到电脑，只有验证码（走通知/云端路径）还在同步。

原因：为了读短信数据库，daemon 改成 root（uid 0）启动；而 Android 10+ 只允许 shell/system/前台
进程读剪贴板，root 的 `app_process` 读 `primaryClip` 永远为空。另外 `setPackage("app.syncboard")`
的广播也不会送到 root 进程（它不是该包的 uid），所以模块用广播把剪贴板推给 daemon 同样无效。

裁决：剪贴板由 SystemUI 模块（system uid）负责采集——既挂 `addPrimaryClipChangedListener`，也每
1.5 秒轮询兜底，内容写入 `<SystemUI files>/clip.txt` 并广播 `app.syncboard.CLIP_SYNC`（不带包名）。
daemon 每 1.2 秒读 `clip.txt`，变化就调 `Engine.onExternalClip()` 走原来的 `clip.text` 链路；
App 进程里的引擎继续用广播（它本身属于该包，能收到）。

否决：把 daemon 改回 shell（短信库读不到）；只靠广播（root 进程收不到，实测无效）；
让模块直接连 daemon 的 IPC 端口（跨 uid，权限模型不放行）。

## ADR-0028（已定）SystemUI 采用轻核心与按需模块，不以关闭功能换资源

裁决：SystemUI 常驻部分只保留剪贴板事件、轻量队列、连接协调和系统写入代理；
相册处理、图片指纹、历史、文件传输、云队列、通知摘要和 AI 使用独立执行器并按需初始化。
每个模块必须有启动、配置变更和拆除入口；空闲时不得持续解码图片、扫描全量历史或执行无关网络请求。

理由：

- 引擎功能增长后，单一对象的线程、定时器、数据库和图片缓存会扩大 SystemUI 的故障与内存影响面。
- `syncclipboard-xposed` 的懒加载历史、队列上限、完整 shutdown 和热重载边界值得借鉴。
- 产品核心承诺是 App 关闭后仍无感同步，不能通过停掉截图监听、延迟连接或要求打开 App 来节省资源。

实施约束：

- 没有配置云时不创建云线程和云定时器。
- 系统监听器存在时只保留低频兜底；监听器失效时自动恢复较快的轮询。
- 图片原图不长期驻留 SystemUI 内存，普通历史保留缩略图和本机媒体引用。
- 心跳采用自适应间隔，活动事件立即触发，连续空闲后逐步延长。
- 优化前后必须用同一手机、同一电脑数量和同一功能开关做 PSS、CPU、线程和唤醒对比。

代价：模块边界和生命周期代码增加，局部实现比单个大对象复杂；通过统一模块接口、
资源基线和故障注入测试控制复杂度。
