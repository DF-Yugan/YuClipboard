# 开源生态调研（2026-12）

数据来自 GitHub 仓库页与项目文档；星数为调研时点近似值，会变化。结论按「对 ClipBridge 的可用性」给出，不追求完整榜单。

## 1. 剪贴板同步类

| 项目 | 许可证 | 规模 | 关键实现 | 对我们的价值 |
|------|--------|------|---------|-------------|
| SyncClipboard | MIT | 5.3k★，C#，日更 | 桌面客户端内置服务器；官方服务器 ASP.NET Core + SignalR 推送；WebDAV/S3 仅实时；文本/图片/文件/历史 | **协议参考首选**：`/SyncClipboard.json` + `/file/<name>`，hash=SHA-256；MIT 可复用 |
| syncclipboard-mobile | — | RN/Expo | Shizuku API 后台同步；手动触发；验证码上传 | Shizuku 路线实证 |
| syncclipboard-xposed | Apache-2.0 | 66★ | LSPosed 注入 **`com.android.systemui`**；双向自动、分享上传、历史、验证码；省电退避 30s→5min | **SystemUI 方案的实证**，作用域选型依据 |
| SyncBoard | MIT | 较新、星少 | Rust/Tauri + Kotlin；uid 2000 守护进程；自定义 TCP 53317 + AES-GCM；事件驱动；OTP 3s 轮询 | **协议与回环抑制最干净**，可直接对照 docs/protocol.md |
| Sefirah | — | 3.1k★ 桌面 | Shizuku 优先 / ADB 兜底 / 无障碍最后；文件、通知、短信、投屏；Android 15 敏感通知需 appops | 降级链路设计参考；作者暂停 PR 做重构 |
| ClipCascade | GPL-3 | 2k★ | READ_LOGS + 悬浮窗抢焦点读剪贴板 | 反面教材：该 hack 脆弱，**不采用** |
| ClipShare | — | 357★ | 跨平台，Android 10+ 后台 | 一般参考 |
| UniClipboard | AGPL-3 | 2.1k★ | Go 核心，E2E P2P 配对，文本/图片/文件/文件夹，CLI | 理念参考，**AGPL 不复制代码** |

## 2. 文件传输类

| 项目 | 许可证 | 规模 | 协议 | 结论 |
|------|--------|------|------|------|
| LocalSend | MIT | 101.8k★ | HTTPS REST，TCP/UDP 53317，动态自签证书 + 证书固定，无外网依赖，CLI | **文件传输直接对标**；生态最大、跨平台最全 |
| PairDrop | — | 12k★ | 浏览器 P2P | 仅作体验参考 |
| KDE Connect | GPL | 1.5k★（Android） | 插件式，文件/通知/剪贴板 | Windows 非一等公民；剪贴板能力弱于预期 |

## 3. 验证码类

| 项目 | 许可证 | 规模 | 做法 | 结论 |
|------|--------|------|------|------|
| otphelper | — | 957★ | 完全离线、无 INTERNET 权限；通知监听 + 短信广播；正则规则 + 忽略规则 | **规则集与误判处理的最佳参考** |
| XposedSmsCode | — | — | root/Xposed，短信+通知验证码 | 仅作 hook 点参考 |

## 4. 三个必须知道的事实

1. **后台读剪贴板**：Android 10+ `ClipboardService` 只放行前台 App、默认输入法，以及 **shell uid(2000)**（系统显式豁免）。因此 Shizuku / adb 守护进程 / LSPosed 注入是仅有的三条路。
2. **Android 15 敏感通知**：含验证码的通知对 `NotificationListenerService` 隐藏内容，需 `adb shell appops set <pkg> RECEIVE_SENSITIVE_NOTIFICATIONS allow`。所有「通知提取验证码」方案都受此影响。
3. **实时同步 = 事件触发 + 长连接推送**，不是轮询。轮询只出现在 WebDAV/S3 后端、断线补拉、以及 Android 16 下短信只能 3s 轮询的场景。

## 5. 取舍结论

- 不自研传输层：局域网直连 + 发现 + 分块/断点，直接对标 LocalSend/SyncBoard 的成熟做法。
- 不复用 SyncClipboard 服务端代码（C#/ASP.NET），但**复用其 HTTP 语义**（JSON 描述 + 二进制分离），降低客户端心智负担。
- 协议细节见 [protocol.md](protocol.md)，架构见 [architecture.md](architecture.md)。
