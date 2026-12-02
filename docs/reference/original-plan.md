# 剪贴板同步 + 短信验证码 + 局域网文件传输项目构想

## 1. 项目目标

做一套个人自用的 Windows ↔ Android 工具，包含三条主线：

1. **剪贴板双向同步**：Windows 复制后手机可粘贴，手机复制后 Windows 可粘贴。
2. **短信/通知验证码识别**：识别验证码后写入剪贴板，并可选同步到电脑。
3. **局域网文件互传**：电脑拖拽文件发到手机指定文件夹；手机通过系统分享发送到电脑指定文件夹。

可优先复用开源 SyncClipboard Server + 配套 Xposed 模块；自定义需求再 fork Android 模块修改。

## 2. 参考开源项目

| 项目 | 用途 |
|---|---|
| `Jeric-X/SyncClipboard` | 桌面端剪贴板同步，支持自建 Server、WebDAV、S3；服务器模式使用 SignalR 实时同步 |
| `shaklow/syncclipboard-xposed` | LSPosed 模块，对接 SyncClipboard Server/WebDAV/S3，支持剪贴板静默同步、短信和通知验证码上传 |
| `jd1378/otphelper` | 离线从短信/通知提取验证码的 Android 应用，可参考正则和规则 |
| `XposedSmsCode` | LSPosed 验证码模块，支持短信验证码复制、通知验证码、自定义正则 |
| LanShare / LANDrop | 局域网文件传输参考：设备发现、拖拽接收、信任免确认、文件传输流程 |

## 3. 总体架构

```text
Windows 托盘客户端
  ├─ 剪贴板监听 / 读取 / 写入
  ├─ 文件拖拽接收与发送
  └─ 连接中转服务器或手机直连

中转层（二选一）
  ├─ MVP：局域网 HTTP 服务 + UDP/mDNS 发现 + WebSocket 进度
  └─ 复用：SyncClipboard Server（SignalR）做剪贴板与验证码同步

Android App
  ├─ 分享 Activity：接收系统 Sharesheet 传来的文件 Uri
  ├─ 本地 HTTP 服务：接收电脑上传文件
  ├─ 上传模块：把手机文件发到电脑
  └─ LSPosed 模块（可选增强）：后台剪贴板 hook、短信/通知验证码 hook
```

## 4. 模块一：剪贴板双向同步

### 4.1 Windows 端

- 后台托盘程序，隐藏消息窗口。
- 使用 Win32 API：
  - `AddClipboardFormatListener` 注册剪贴板监听。
  - `WM_CLIPBOARDUPDATE` 接收剪贴板变化消息。
  - `OpenClipboard` / `GetClipboardData` 读取文本、图片、文件列表。
  - `SetClipboardData` 或 OLE Clipboard 写入远端剪贴板内容。
- 去重：来源设备 ID + 内容 hash + 时间戳；忽略本机刚发出的内容，避免回环。
- 第一版只做文本；图片、文件列表放第二版。

### 4.2 Android 端

普通 App 基础版：

- 前台 Service 保持与服务器/对端连接。
- 收到远端剪贴板后调用 `ClipboardManager.setPrimaryClip()` 写入本机。
- 后台读取剪贴板受 Android 10+ 限制；普通后台监听可能拿到空值。

LSPosed 增强版：

- 模块作用域选择 System Framework（`system_server`）。
- Hook 剪贴板服务中“设置主剪贴板”的内部方法，在 `afterHookedMethod` 取出 `ClipData` 文本，交给 App 服务上传。
- 不同 Android 版本和 OEM 的内部方法名可能不同，需要按 AOSP 源码和 `dumpsys clipboard` 做 fallback。
- 同时处理后台防冻结：系统自启动、电池无限制、常驻通知；必要时 hook 进程冻结逻辑。

### 4.3 同步消息示例

```json
{
  "type": "clip",
  "device": "windows-pc",
  "mime": "text/plain",
  "hash": "sha256(内容)",
  "text": "剪贴板内容",
  "ts": 1733136000000
}
```

## 5. 模块二：短信/通知验证码识别

### 5.1 识别方式

验证码识别以**本地正则/规则**为主，不需要云端 OCR 或大模型：

1. 接收短信正文、发送方、时间戳。
2. 关键词命中：验证码、动态码、一次性密码、OTP、code、密码。
3. 提取关键词附近 0–20 字符内的验证码。
4. 字符集：4–8 位数字，或 6 位字母数字混合。
5. 排除手机号、身份证号、金额、订单号、时间戳。
6. 同一短信或同一验证码 30–60 秒内去重。

基础正则：

```regex
(?:验证码|动态码|一次性密码|OTP|code)[^\dA-Za-z]{0,20}([A-Z0-9]{4,8})
```

Fallback：

```regex
\b\d{4,8}\b
```

### 5.2 Android API 路线

- **SMS Retriever API**：短信末尾带 App hash；Play 服务校验后把短信文本交给目标 App；App 仍需自己正则提取验证码。只适合自己能控制短信模板的场景。
- **SMS User Consent API**：不需要 App hash；系统一次性授权后 App 拿到整条短信，再自行解析。
- **普通广播接收器**：注册 `SMS_RECEIVED`，解析 PDU 和 `SmsMessage`；适合任意 App 验证码，但受 ROM 后台回收影响。
- **Xposed hook**：Hook 系统/电话进程短信分发链路，稳定性高于普通广播接收器；适合 LSPosed 环境。

### 5.3 厂商验证码填充说明

小米、其他 Android 厂商的验证码建议主要由输入法、Autofill 服务或系统短信 App 在本地用规则识别，再在输入框上方提供填充建议；一般不公开“读取系统识别结果”的 API。系统通常不会主动把验证码放入剪贴板。

短信到达手机本身不走互联网；本地识别也不走网。联网只出现在：Play 服务 Retriever/Consent 通道、App 把验证码提交业务服务器校验。

### 5.4 安全规则

- 验证码不要写日志、不要进入长期剪贴板历史。
- 可选：验证码只写入手机剪贴板，不同步到 Windows。
- 同步 OTP 时单独标记类型，并设置短有效期。

## 6. 模块三：局域网文件互传

### 6.1 Android 分享入口

在 `AndroidManifest.xml` 为接收 Activity 注册：

- `Intent.ACTION_SEND`：单个文件或文本。
- `Intent.ACTION_SEND_MULTIPLE`：多个文件。
- MIME：图片、视频、音频、文档、文本、通用文件。

Activity 从 Intent 读取：

- 单个：`EXTRA_STREAM` Uri。
- 多个：`ArrayList<Uri>`。
- Uri 一般是 `content://...`，必须通过 `ContentResolver.openInputStream()` 读取，不能当本地路径使用。

### 6.2 手机保存目录

| 方案 | 阶段 | 说明 |
|---|---|---|
| App 私有目录 | MVP | `Android/data/<包名>/files/Receive`，无需额外存储权限，最简单 |
| 公共 Downloads | 第二版 | 通过 MediaStore 写入 Downloads，系统文件管理器可见 |
| SAF 自选目录 | 第二版 | `ACTION_OPEN_DOCUMENT_TREE` 选择并持久化 Tree Uri，用 DocumentFile 写入 |

### 6.3 Windows 拖拽接收

- WPF/WinForms 窗口开启 `AllowDrop`。
- `DragEnter` 判断 `DataFormats.FileDrop`。
- `Drop` / `PreviewDrop` 取出文件路径数组。
- 拖放事件触发后直接开始传输；不再弹二次接收确认。

电脑接收目录在设置中配置，例如：

```text
D:/Inbox/Phone/
```

可按日期、来源设备建子目录。

### 6.4 设备发现

MVP 可选其一：

- UDP 广播：各端定时广播设备名、IP、端口，实现简单，适合家庭网络。
- mDNS / DNS-SD：更标准，跨平台发现稳定，使用 Zeroconf 库。

### 6.5 传输协议选择

| 协议 | 优点 | 适合阶段 |
|---|---|---|
| HTTP multipart + WebSocket 进度 | 开发最快，原生客户端易对接 | MVP 文本、图片、普通文档、压缩包 |
| TCP 自定义协议 | 性能高，可做分片、断点续传、校验 | 大文件第二版 |
| WebRTC DataChannel | P2P 直连、可跨网络 | 纯局域网非优先；外网中继时再考虑 |

### 6.6 文件传输流程

**电脑 → 手机**

1. 用户拖文件到电脑窗口。
2. 电脑发送元信息：文件名、大小、MIME、hash。
3. 文件流上传到手机 HTTP 服务。
4. 手机写入配置目录。
5. 返回完成状态；进度通过 WebSocket 或轮询刷新。

**手机 → 电脑**

1. 用户在系统 Sharesheet 选择本 App。
2. App Activity 收到文件 Uri。
3. 读取 Uri 数据流，上传到电脑接收接口。
4. 电脑保存到指定目录并返回完成。

## 7. 配对与免确认

1. 首次连接：电脑和手机显示配对码或设备指纹，用户确认信任。
2. 信任后：拖拽即发送；分享到 App 即上传。
3. 传输中只显示进度、速度、文件名、完成状态。
4. 规则：只接受信任设备；只监听局域网；限制单文件大小；重名自动追加序号；文件名过滤 `..`、路径分隔符和非法字符。

## 8. MVP 功能边界

先实现：

- Windows ↔ Android 文本剪贴板双向同步。
- 手机分享文件到电脑指定目录。
- 电脑拖拽文件到手机指定目录。
- UDP 或 mDNS 设备发现。
- 传输进度、完成状态、失败重试、重名处理。
- 短信/通知验证码基础正则提取；可先只复制到手机剪贴板。

第二版：

- LSPosed 后台剪贴板 hook。
- LSPosed 短信/通知 hook 与防冻结。
- 图片、文件、剪贴板历史同步。
- 文件夹整体传输、分片、断点续传、hash 校验。
- 公共 Downloads / SAF 自选目录。
- 外网中继或 WebRTC 直连。

## 9. 建议技术栈（可替换）

- Windows 客户端：C# WPF/WinForms，或 Python Qt；内嵌本地 HTTP 服务。
- Android App：Kotlin；分享 Activity；OkHttp/Retrofit 上传；本地 HTTP 服务。
- 实时通道：WebSocket 进度推送；剪贴板可优先复用 SyncClipboard Server 的 SignalR。
- 发现：UDP 广播或 Zeroconf/mDNS。
- 安全：局域网配对密钥；如需外网访问再加 TLS 和访问控制。

## 10. 待验证清单

- Android 版本、ROM、LSPosed 模块作用域与 hook 方法名是否兼容。
- MIUI/HyperOS 自启动、后台无限制、通知访问权限配置。
- `content://` Uri 流读取、临时权限和大文件流式写入。
- 重名、覆盖、失败重试、hash 校验、文件名清洗。
- 剪贴板回环去重：来源设备、内容 hash、时间戳。
- 验证码误识别排除规则：手机号、金额、订单号、时间戳。
