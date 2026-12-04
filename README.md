# YSync

> 复制在这边，粘贴在那边。
>
> Windows ↔ Android 的剪贴板、截图、验证码、通知与文件同步工具。

[官网](https://ysync.df-yugan.online/) ·
[下载](https://ysync.df-yugan.online/#download) ·
[问题反馈](https://github.com/DF-Yugan/YuClipboard/issues) ·
[架构文档](docs/architecture.md)

![YSync — Windows 与 Android 之间的同步工具](https://ysync.df-yugan.online/assets/og.png)

YSync 把 Windows 和 Android 之间最琐碎的几秒钟接起来。电脑截完图，手机里直接转发；
手机上收到的验证码，电脑前直接粘贴；手机通知弹到 Windows，不必频繁解锁。

局域网直连优先，跨网络文本走端到端加密的云中继。文件与图片只在局域网传输，不上云。
项目开源，使用 MIT 协议。

## 三个日常场景

### 电脑截图，手机直接用

电脑截图几秒内进入手机相册，可从通知栏直接分享到微信、QQ 或其他应用。发送后可自动清理，
不必让相册堆满一次性截图。

### 手机验证码，电脑直接粘贴

短信验证码通过独立消息链路提取后写入 Windows 剪贴板。登录网页时直接 `Ctrl+V`，
不需要拿起手机。

### 手机通知，电脑看一眼

手机通知镜像到 Windows 通知中心。开会或不方便解锁手机时，也能快速判断是否需要处理。

## 核心能力

| 能力 | 说明 |
|---|---|
| 双向剪贴板 | Windows 与 Android 双向同步文本、链接和图片 |
| 截图同步 | 电脑截图自动进入手机相册，支持通知栏分享与自动清理 |
| 验证码同步 | 从短信中提取验证码并写入电脑剪贴板，走独立通道 |
| 通知镜像 | 手机通知显示在 Windows 通知中心，不写入剪贴板 |
| 文件互传 | 同一局域网内双栏浏览和传输，文件不经过服务器 |
| 断线补发 | 文本本地排队，重新连接后按顺序补发 |
| 本地历史 | 最近同步内容可搜索、置顶和清理 |
| 多设备 | 支持手机与多台 Windows 电脑配对、自动重连和文件互通 |
| 固定短语 | 在主管理中心保存常用账号、手机号、回复模板与日期变量 |
| 可选 AI | 桌面端可接入 DeepSeek、OpenAI 兼容接口或本地 Ollama |

## 安全边界

- 配对时交换 Ed25519 长期公钥。
- 会话通过 X25519 ECDH 派生，使用 HKDF-SHA256、AES-256-GCM 和双向单调计数器。
- 服务器中继只能看到路由信息与密文，离线队列落库的也是密文。
- 文件和图片只在同一局域网直传，不上传服务器。
- 密码管理器标记为敏感的内容默认不同步、不写入历史。
- 云端不可达时自动退回纯局域网模式。

详见 [安全与架构说明](docs/architecture.md)。

## 当前限制

YSync v1 面向已经 root 并安装 LSPosed 的 Android 设备：

- Android 10 及以上；
- 使用 LSPosed 启用 YSync 模块；
- 模块作用域勾选 `com.android.systemui`；
- 手机 App 可以被关闭，同步引擎仍运行在 System UI 中。

当前不支持 iPhone、macOS 或 Linux，也不使用 Shizuku、无障碍服务或 adb 常驻守护进程。

## 快速开始

### 1. 安装 Windows 端

从[官网下载页](https://ysync.df-yugan.online/#download)下载安装包。Windows 10/11 自带 WebView2，
安装后 YSync 常驻托盘，可配置开机启动。

### 2. 安装 Android 端

安装 APK，在 LSPosed 中启用 YSync 模块，将作用域设为 `com.android.systemui`，然后重启 System UI。
App 与 LSPosed 模块在同一个 APK 中。

### 3. 配对

两端打开配对页，扫码或输入绑定码，核对设备指纹后确认。配对完成后，同一网络下会自动重连。

## 与 SyncBoard 的关系

YSync fork 自 [copylee711/SyncBoard](https://github.com/copylee711/syncboard) v0.4.3（MIT）。
上游提供了双向剪贴板、双栏文件管理、扫码配对和 E2E 加密基础。

| 能力 | 上游 SyncBoard | YSync |
|---|---|---|
| Android 特权路径 | shell 守护进程，依赖 adb 启动 | **LSPosed 注入 `com.android.systemui`** |
| 跨网络 | 局域网 | 局域网优先，加密云中继兜底 |
| 文件传输 | 局域网 | 局域网直传，不经过云 |
| 手机截图 | 基础同步 | 相册归档、通知栏分享、自动清理 |
| 邮件与 AI | 无 | 服务端 IMAP 摘要、验证码提取与桌面 AI 工作台 |
| 品牌与更新 | SyncBoard | YSync 自有品牌、官网和更新源 |

上游 README 与许可证存档在 [`docs/reference/`](docs/reference/)。新增部分同样以 MIT 发布。

## Quick Panel 状态

实验性的 Quick Panel、`Alt+V` 和 Windows+V 接管已经从当前稳定桌面构建中剥离并归档。
恢复条件、源码位置和验收清单见 [Quick Panel Archive](docs/quick-panel-archive.md)。

主管理中心仍保留剪贴板历史、固定短语管理和 PC-to-PC 加密片段同步。

## 技术栈

- Windows：Tauri 2、Rust、WebView2。
- Android：Kotlin、Jetpack Compose、LSPosed。
- 传输：TCP/UDP 局域网协议、X25519 + AES-256-GCM、加密云中继。
- 服务端：Linux、systemd、SQLite、IMAP 与可选 AI 处理。

## 从源码构建

Windows 桌面端需要 Rust、Visual Studio C++ Build Tools 和 WebView2：

```powershell
cd desktop
cargo build --release -p syncboard
```

产物位于 `desktop/target/release/syncboard.exe`。内部包名与部分兼容标识仍保留 `syncboard`，
用于兼容已有配对、配置目录与升级路径。

Android 端需要 JDK 17 和 Android SDK：

```powershell
cd android
.\gradlew.bat assembleDebug
```

## 文档

- [产品愿景](docs/vision.md)
- [架构](docs/architecture.md)
- [决策记录](docs/decisions.md)
- [部署](docs/deploy.md)
- [云中继与邮件](docs/cloud-relay-and-mail.md)
- [协议](docs/protocol-syncboard.md)
- [路线图](docs/roadmap.md)
- [品牌说明](docs/ysync-branding.md)

## 许可证

本项目基于 SyncBoard 修改，以 [MIT License](LICENSE) 发布。

官网：[ysync.df-yugan.online](https://ysync.df-yugan.online/)

作者：[鱼干](https://df-yugan.online/)
