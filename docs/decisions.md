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

- 决策：`relay.df-yugan.online`（WSS）、`api.df-yugan.online`（与 relay 同进程）、`blob.df-yugan.online`（OSS 自定义域）、`status.df-yugan.online`。
- 依据：用户确认这些子域均未占用；主域名已备案，指向同一台 ECS 无需再备案。

