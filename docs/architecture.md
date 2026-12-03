# 架构设计

## 1. 总览

```
        ┌──────────────── 控制面（可选云服务器）────────────────┐
        │ 设备配对 · 公钥登记 · 在线状态 · 离线文本队列 · 信令   │
        └──────────────────────┬───────────────────────────────┘
                               │
   Windows ◄──────── 数据面 ───┴───► Android
      │ ① 局域网直连（优先）
      │ ② 云中继（兜底）
      │ ③ 文件/图片：仅局域网，跨网不同步
```

**原则**：控制面负责「找到对方 + 断线补救」，数据面负责「传内容」，两者解耦。没有云服务器时，仅凭局域网发现也能完整工作（单机可用性优先）。

## 2. 端侧职责

### Windows 客户端

- 剪贴板监听：`AddClipboardFormatListener` + `WM_CLIPBOARDUPDATE`（事件驱动，零轮询）。
- 采集：文本 / 图片 / 文件列表；生成内容 hash（SHA-256），去抖 200–300 ms。
- 传输：局域网 TCP/QUIC 直连；失败或超时（300 ms 竞速）走云中继。
- 写剪贴板：`SetClipboardData`，写入前记录自身 hash + 剪贴板序列号用于回环抑制。
- 托盘常驻；无主窗口；配置持久化。

### Android App

- 传输 / 加密 / 落盘 / 历史 / UI。
- 前台服务（`dataSync` 类型）保活长连接。
- 接收事件源抽象：`ClipboardEventSource` 三个实现 —— LsposedSource / ShizukuSource / ManualSource。
- 写剪贴板：`ClipboardManager.setPrimaryClip`（不受限），写入后广播抑制信息给事件源。

### LSPosed 模块（A 档）

- 常驻主引擎作用域：`com.android.systemui`。负责剪贴板事件、图片/文件落盘、设备控制、
  通知监听兜底和同步引擎生命周期。
- 通知增强作用域：`system` / `system_server`。只 Hook
  `NotificationManagerService.enqueueNotificationInternal`，把通知转发给 SystemUI。
- 短信增强作用域：`com.android.providers.telephony`。只 Hook 短信 Provider 的 `insert`，
  把新收件箱行转发给 SystemUI。
- 附加 Hook 不运行同步引擎、不访问网络、不落业务数据，也不修改短信 Provider 的内容。
- 所有系统事件最终进入 SystemUI 引擎统一去重；异常只记日志，不向宿主进程抛出。

| 作用域 | 对应的用户功能 | 是否必需 |
|---|---|---|
| `com.android.systemui` | App 关闭后同步、剪贴板读写、图片相册、文件接收、手机控制 | 是，核心 |
| `system` / `system_server` | 不依赖 App 的通知和 5G 消息验证码捕获 | 是，通知可靠性 |
| `com.android.providers.telephony` | 不依赖 App 常驻的短信和验证码捕获 | 是，短信可靠性 |

通知同时存在 system_server 与 SystemUI 两条捕获路径，用于覆盖 Android 版本和 ROM 差异。
两条路径都进入 SystemUI 引擎去重，转发消息带来源标记，真机日志可区分
`system_server` 和 `systemui`；某一路径失效时另一条仍可工作。

### Shizuku 用户服务（B 档）

- `Shizuku.bindUserService` 启动 `ClipboardUserService`（shell uid）。
- 在服务内注册 `addPrimaryClipChangedListener`、读取、写回。
- 与 App 通过 LocalSocket 通信；Shizuku 掉线时自动重绑并上报状态。

## 3. 连接建立（局域网优先）

```
事件发生
 ├─ 已有活跃 LAN 连接 → 直接发送
 └─ 无 LAN 连接
     ├─ 与云端长连接发送同时进行（并发竞速）
     ├─ UDP 广播 / mDNS 发现（300 ms 超时）
     ├─ 命中则 TCP connect + 握手（≈ 1 RTT）
     └─ 任一成功即切换为 LAN 主通道，云通道转为备用
```

- 竞速期间同一消息用 `messageId` 去重，接收端只接受一份。
- 文件/图片**不参与竞速**：只走 LAN；跨网时立刻返回 `transfer.unavailable(not-on-lan)`，不排队、不重试、不走服务器（ADR-0014）。
- AP 隔离 / 跨 VLAN 检测：以「TCP 握手成功」为准，广播可达不算通。
- LAN 断链后每 30–60 s 轻量重探，恢复即切回。

## 4. 安全

- 配对：二维码 / 6 位码 + 指纹确认，交换长期公钥（Ed25519）。
- 会话：X25519 ECDH 派生，HKDF-SHA256 出双向密钥；AES-256-GCM，每方向单调计数器作 nonce。
- 服务端零知识：只见密文与路由元数据；不做内容落库（离线队列除外，且加密）。
- 敏感内容：尊重 `ClipDescription.EXTRA_IS_SENSITIVE`，默认不同步、不落历史。
- 验证码：只提取 4–8 位数字片段，原文不入库；可配置「N 秒后清空剪贴板」。

## 5. 资源与耗电策略

- 两档模式：**实时档**（保持连接，心跳 90 s）/ **省电档**（不保持连接，亮屏/解锁对齐 + UDP 唤醒）。
- 事件在特权进程内做内存环形队列（容量约 50 条），App 被冻结不丢，唤醒后补发。
- 大对象不驻留特权进程内存：传路径/fd，流式哈希与加密。
- 禁止 `WakeLock` 硬保活；用前台服务 + 引导用户忽略电池优化。
- 压缩：> 4 KB 文本 zstd；图片 PNG 必要时重编码。

## 6. 失败与降级

| 场景 | 行为 |
|------|------|
| 云服务器不可达 | 纯局域网模式，功能不降级（除非跨网） |
| LAN 不通 | 云中继兜底 |
| 特权能力失效（模块未启用 / Shizuku 掉线） | 降为手动档，UI 明确提示原因与修复步骤 |
| 连接断开 | 指数退避重连（1→2→4…60 s + 抖动），重连后全量对齐一次 |
| 内容过大 | 文本 > 1 MiB 拒绝；文件分块 + 断点续传 |

## 7. 待定

- 桌面端技术栈：Tauri/Rust（内存最优、单文件小）vs .NET/Avalonia（生态与 WinUI 集成好）。
- 局域网传输底层：TCP 自研帧 vs QUIC（迁移/多路复用/0-RTT）。
- 云中继语言与部署形态（自建 VPS / Serverless）。
