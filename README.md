# YuClipboard

> Windows ↔ Android 的剪贴板 / 文件 / 通知 / 邮件同步工具。
> 局域网直连优先，阿里云上海中继兜底；手机端 v1 只支持已 root + LSPosed 的设备。

## 来源与许可证

本项目 fork 自 [copylee711/SyncBoard](https://github.com/copylee711/syncboard) v0.4.3（MIT）。
桌面端（Tauri 2 + Rust）与 Android 端（Kotlin Compose）的双向剪贴板、双栏文件管理、
验证码同步、通知转发、扫码配对、E2E 加密均来自上游。

上游原始 README 与许可证存档在 `docs/reference/`。本仓库新增部分同样以 MIT 发布。
上游协议文档：`docs/protocol-syncboard.md`。

## 与上游的差异（规划中）

| 能力 | 上游 SyncBoard | YuClipboard |
|---|---|---|
| 手机端特权 | shell(uid 2000) 守护进程，adb 启动 | **LSPosed 模块注入 `com.android.systemui`**，不依赖 adb |
| 跨网络 | 仅局域网 | 云中继隧道（只转发密文，不碰文件字节） |
| 邮件 | 无 | 服务端 IMAP 监听 + LLM 摘要 / 验证码提取 |
| 品牌与更新 | SyncBoard | YuClipboard（自有更新源、图标、文案） |

## 五条产品约束

1. Android 10+ 普通应用后台不可读剪贴板；写不受限 → 特权路径集中在一处。
2. v1 只走 LSPosed（用户自备 root + LSPosed），不做 Shizuku / 无障碍 / adb 守护进程。
3. 服务器只做控制面与密文转发；文件与图片只走局域网，不经云。
4. 通知只弹 Windows 通知，**禁止**写入剪贴板；验证码走独立通道。
5. 敏感内容（密码管理器标记）默认不同步。

## 目录

- `desktop/` 桌面端（Tauri 2 workspace：`core` + `app`）
- `android/` Android 端（Kotlin Compose，minSdk 29）
- `docs/` 需求、架构、协议、部署、ADR、路线图；`docs/reference/` 上游存档与 M1 自研原型
- `third_party/` 调研用的上游源码快照（不参与构建）

## 构建

桌面端（Windows，需 Rust + WebView2）：

```bash
cd desktop
cargo build --release        # 产物 target/release/syncboard.exe（后续改名）
```

Android（需 JDK 17 + Android SDK）：

```bash
cd android
./gradlew assembleDebug
```

LSPosed 模块与 App 同 APK 发布，安装后在 LSPosed 中启用并把作用域勾选 `com.android.systemui`。

## 文档索引

- 需求基线：[vision.md](docs/vision.md)
- 架构：[architecture.md](docs/architecture.md)
- 决策记录：[decisions.md](docs/decisions.md)
- 部署（阿里云）：[deploy.md](docs/deploy.md)
- 控制台步骤：[console-setup.md](docs/console-setup.md)
- 邮件设计：[email.md](docs/email.md)
- 路线图：[roadmap.md](docs/roadmap.md)
