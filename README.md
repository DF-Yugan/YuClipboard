# YuClipboard

> Windows ↔ Android 的剪贴板 / 文件 / 通知 / 邮件同步工具。
> 局域网直连优先，阿里云上海中继兜底；手机端用 LSPosed 拿系统级剪贴板权限。

当前状态：**规划阶段（M0）**。本仓库先沉淀调研结论、架构决策、协议草案与部署方案，代码目录为占位。

---

## 1. 功能范围（v1）

| # | 功能 | 说明 |
|---|------|------|
| 1 | 剪贴板同步 | 电脑 ↔ 手机，文本 + 图片，双向 |
| 2 | 文件互传 | 电脑拖拽到手机指定目录；手机分享到电脑指定目录；断点续传 |
| 3 | 验证码 | 短信/通知验证码自动进手机剪贴板，可同步电脑，N 秒后清空 |
| 4 | 通知同步 | 手机通知镜像到电脑**弹窗**（不写剪贴板）；首次全量，按 App 记忆后可关闭 |
| 5 | 邮件 | QQ/Gmail 的 IMAP 收信 → 规则 + AI 提取摘要/验证码 → 推送到两端的通知（详见 docs/email.md） |

非目标（当前）：iOS、macOS、Linux 客户端；跨网文件/图片同步；公网大文件中转；邮件全文云备份。

## 2. 三条硬约束

1. **Android 10+ 普通应用后台不能读剪贴板**（前台服务也不算）→ 手机 → 电脑的自动同步必须靠特权：v1 只做 LSPosed（注入 `com.android.systemui`），Shizuku 档留作二期。
2. **写剪贴板不受限** → 电脑 → 手机对所有用户全自动，只要 App 与服务在跑。
3. **Android 15+ 隐藏含验证码的敏感通知** → 需 `RECEIVE_SENSITIVE_NOTIFICATIONS` appop（ADB 授予），App 内置引导与检测。

## 3. 能力档位

| 档位 | 手机 → 电脑 | 电脑 → 手机 | 门槛 |
|------|------------|------------|------|
| A. root + LSPosed（v1 主档） | 全自动 | 全自动 | 已具备 |
| C. 纯普通用户（兜底） | 手动（磁贴/分享） | 全自动 | 零 |

Shizuku 档（B）二期补，接口已按 `ClipboardEventSource` 抽象预留。

## 4. 架构

```
        ┌──────── 控制面：阿里云上海 ECS（relay.df-yugan.online）────────┐
        │ 设备注册 · 配对 · 在线状态 · 离线队列 · 邮件 worker · 设置同步   │
        └───────────────────────────┬────────────────────────────────────┘
                                    │ WSS（密文）
  Windows ◄──── 数据面 ────────────┴──────────► Android
     │ ① 局域网直连（UDP 发现 + 并发竞速，优先）
     │ ② 云中继（兜底，纯转发）
     │ ③ 文件/图片：仅局域网直连，跨网不同步
     └─ 端到端加密：X25519 + HKDF + AES-256-GCM（中继零知识）
```

Android 采集（LSPosed 档）：

```
[SystemUI 进程] LSPosed 模块
   ├─ addPrimaryClipChangedListener（后台可收）
   ├─ 去重 / 回环抑制 / EXTRA_IS_SENSITIVE 过滤
   └─ LocalSocket → App 进程
[App 进程] 长连接 · 加密 · 历史 · UI
```

## 5. 技术栈

| 端 | 选型 |
|----|------|
| Windows | Tauri 2.x（Rust 后端 + Web 前端） |
| Android | Kotlin + Compose；LSPosed 模块（Xposed API 102） |
| 服务端 | Rust（axum + tokio-tungstenite）+ Postgres + Caddy |
| 文件/图片 | 仅局域网直传（跨网发送会明确提示不可用） |
| 邮件 | IMAP IDLE（`imap` crate）+ OpenAI 兼容 LLM API |

## 6. 资源预算（验收线）

| 指标 | 目标 |
|------|------|
| Windows 空闲 CPU | < 0.3% |
| Windows 空闲内存 | < 60 MB（Tauri） |
| Android 待机额外耗电 | < 1%/h（WiFi 实时档） |
| 文本同步 p95 | 局域网 < 80 ms；云中继 < 300 ms |
| 1 GB 文件（局域网） | ≥ 30 MB/s |

## 7. 目录

```
docs/        vision / research / architecture / protocol / decisions / roadmap / email / deploy
protocol/    协议测试向量
clients/     desktop（Tauri）、android（App + LSPosed 模块）——占位
server/      云中继与邮件 worker——占位
third_party/ 10 个参考项目源码（.gitignore）
```

## 8. 参考项目与许可证

调研：SyncClipboard 及其移动端/Xposed 模块、otphelper、XposedSmsCode、SyncBoard、Sefirah、LocalSend、ClipCascade、UniClipboard（源码已下载）。对比见 [docs/research.md](docs/research.md)。

许可证：本项目 MIT；不复制 GPL/AGPL 项目的代码（ClipCascade GPL-3、UniClipboard AGPL-3），只借鉴设计。

## 9. 下一步

- [ ] 确认域名子域与服务器信息（见 docs/deploy.md 待确认项）
- [ ] 邮件账号体系与 AI 配置定稿（见 docs/email.md）
- [ ] M1：同 WiFi 文本双向（LSPosed 档）
- [ ] M2：云中继 + 通知同步
- [ ] M3：文件互传
- [ ] M4：验证码 + 邮件
