# YSync 下一大版本开发进度

更新时间：2026-12-04

> 2026-12-04 调整：Quick Panel、Alt+V 和 Win+V 接管已从稳定主系统剥离并归档，当前不再随桌面端构建或启动。恢复条件与源码位置见 `docs/quick-panel-archive.md`。常用片段管理仍保留在主管理中心。

## Git 状态

- 分支：`main`
- 最近提交：`ca6464a docs: pause next version development`
- 工作区包含下一版本半成品改动，尚未提交。
- 未 push。

设计决策已提交：

- `8243b7f docs: record next major direction`
- `59d0646 docs: choose hybrid snippet sync`
- `61ac24c build: add shared version and release checks`

## 已完成并验证

### 版本与发布底座

- 新增根目录 `versions.json`，当前 development 通道为 Windows/Android `0.6.14`、Android versionCode 72。
- 新增 `scripts/version.mjs`：
  - 检查并同步 Cargo、Tauri、Gradle、Cargo.lock 和 NSIS。
  - 预留 development/beta/stable 通道结构。
- 新增 `scripts/release-check.mjs`：
  - 校验当前 Windows 安装器和 Android APK 存在。
  - 输出 SHA-256。
- 版本检查与构建产物校验均已通过。

### 手机控制修复

- 根因：SystemUI 内部引擎处理手机控制时，仍通过广播把请求再次发回 SystemUI 并等待回包。
- 修复：
  - `DeviceOpsModule.execute()` 暴露同进程直接执行入口。
  - SystemUI 引擎直接调用该入口。
  - 旧 root daemon/非 SystemUI 路径继续保留广播兼容。
  - 桌面端媒体控制失败不再静默，会显示错误；音量操作会显示当前音量和最大值。
- Android 已编译、打包、安装并重启 SystemUI。
- 真机验证：点击“音量 +”后，媒体音量从 `5` 变为 `6`。

### Quick Panel 基础版

- `Alt+C` 保留完整主窗口。
- 默认新增 `Alt+V` 呼出 Quick Panel。
- 新增独立 `quick.html`、`quick.css`、`quick.js` 和 `quick_panel.rs`。
- Quick Panel 支持：
  - 最近剪贴板搜索。
  - 方向键选择。
  - Enter 粘贴。
  - Shift+Enter 只复制。
  - Ctrl+1…9 快速粘贴。
  - Esc 关闭。
  - 失去焦点自动隐藏。
  - 托盘菜单“剪贴板快捷面板”。
  - 图片缩略图展示。
- Windows 使用原前台窗口句柄，关闭面板后恢复该窗口并发送 Ctrl+V。
- Quick Panel 已在真实 WebView 中成功打开，视觉与最近文本记录显示正常。
- 自动粘贴增加等待窗口隐藏、恢复目标焦点、Modifier 分步发送和主线程执行。
- 同权限 YSync 文本域端到端已验证成功；Codex 测试环境中的记事本和资源管理器均为高完整性级别，
  Windows UIPI 会阻止普通权限 YSync 向这些窗口注入输入，因此无法在该环境完成跨进程验证。

### 1 天持久历史

- `ClipSync` 已从纯内存文本历史扩展为：
  - 最多 30 条、最长 1 天。
  - 文本和图片。
  - 文本最多 20,000 字符。
  - 图片原图保存在私有 `clip-history/image-<id>.png`，缩略图最长边 160 px。
  - UI 使用数据 URL 缩略图，不加载原图。
  - 历史索引 `history.json`。
  - 超时、超量和重复项自动清理对应图片。
  - 图片去重使用内容哈希。
- Windows 覆盖保存历史文件、过期索引、缺失图片和孤立图片清理均有自动测试。
- 新增 `clip_recopy_id` 和 `quick_activate`。
- 主窗口历史页面已支持图片缩略图和新 ID 复制。

### 常用片段

- 新增本地 `snippets.json`，支持纯文本、置顶、编辑、删除、版本号和 200 条上限。
- 支持 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{year}}`、`{{month}}`、
  `{{day}}`、`{{weekday}}` 日期变量。
- 主窗口剪贴板页支持创建和编辑片段；Quick Panel 中置顶片段始终排在普通历史前。
- PC↔PC 通过现有端到端加密会话发送 `snippet.sync`，只发给 Windows 对端。
- 删除改为 60 天墓碑，重连时同步完整快照，避免离线电脑把删除项重新复活。
- 冲突采用版本号、更新时间和删除优先的 last-write-wins 规则。
- 本地存储、墓碑合并和加密会话消息解析均有自动测试。
- 新增服务器密文信封兜底：
  - 每台电脑用已配对 PC 的会话 PSK 分别加密完整片段快照。
  - 服务器按“接收方 peer id + 发送方 peer id”保存最新一封密文，不保存明文。
  - 云端连接成功时拉取并逐信封解密合并；连接期间每 5 分钟兜底拉取。
  - 服务器端点 `/v1/snippet-envelopes` 已在服务器增量构建目录通过 `cargo check`。
- 当前密文信封尚未部署到线上服务；发布阶段需要一起部署服务器和客户端。

### Hook 范围审计

- 真机确认 LSPosed 配置为 `com.android.systemui`、`system`、`com.android.providers.telephony`。
- SystemUI 承载核心引擎；system_server 只转发通知；短信 Provider 只转发新收件箱行。
- 通知双路径最终在 SystemUI 引擎统一去重，新增 `system_server`/`systemui` 来源日志。
- 作用域与功能映射已写入 `docs/architecture.md`。

### 资源优化路线

- `docs/next-major-direction.md` 新增“资源与架构优化路线”。
- `docs/decisions.md` 新增 ADR-0028：SystemUI 采用轻核心与按需模块，不以关闭功能换资源。
- 历史缩略图已从 360 px 降至 160 px，并清理过期/孤立图片文件。

### 桌面主动 AI

- 新增桌面 AI 工作台：总结、翻译、改写、提问。
- 支持 DeepSeek、OpenAI 兼容接口和本机 Ollama。
- API Key 使用 Windows DPAPI 加密保存，配置文件中不出现明文。
- 请求前限制输入 20,000 字符，输出限制 20,000 字符，默认温度 0.2、超时 90 秒。
- AI 结果只写本机剪贴板，不覆盖原文、不自动发送手机、不进入普通历史。
- Quick Panel 支持 `Ctrl+Enter` 对当前选中文字做 AI 总结，短结果就地显示。
- 新增供应商端点/默认模型、提示词、OpenAI 兼容 HTTP 响应解析和 DPAPI 往返测试。
- Quick Panel 隐藏 15 秒后自动销毁 WebView；再次呼出按需创建，兼顾秒开与常驻内存。

### Windows+V 高级接管

- 新增默认关闭的“接管 Windows+V”设置，开启后由低级键盘 Hook 拦截 Win+V 并打开 YSync Quick。
- 关闭开关后 Hook 不再处理任何按键，系统原生 Windows+V 立即恢复。
- 不替换系统剪贴板历史，不修改 Explorer；Hook 只在用户显式开启时生效。
- 仍需在真实桌面发布回归中验证 Win 键组合、UIPI 和不同键盘布局。

### 桌面快捷呼出稳定性（开发中）

- `Alt+C` 保留打开完整管理中心；`Win+V` / `Alt+V` 打开 Quick，不再混用入口。
- 移除对应用共享 `msedgewebview2.exe` 子进程的全局终止，修复窗口快速重建时的 BEX64 闪退风险。
- 新增 WinEvent 前台窗口跟踪，忽略 YSync 自身与系统 Shell，关闭 Quick 后恢复到原输入窗口。
- 粘贴改为串行任务：隐藏 Quick、恢复目标、写剪贴板、发送粘贴、回环抑制按固定顺序执行。
- Quick 增加点击防重入，避免快速双击同时提交两次粘贴。
- Win+V 低级键盘 Hook 只投递到 Tauri 主线程，不在 Hook 回调里直接创建 UI。

### 手机四 Tab UI

- 主导航统一为：首页、历史、传输、设置。
- 历史页新增手机本机持久文字历史：
  - 最多 30 条、最长 1 天、按内容去重。
  - 只记录普通剪贴板文字；验证码通知/邮件代码不进入历史。
  - 支持点击重新复制、刷新和清空。
  - 数据文件位于 SystemUI 私有目录，App 关闭后继续记录。
- 传输页接收真实 `fileProgress`、`fileDone`、`fileFailed` 事件，显示最近任务和最近同步时间。
- 首页、历史和传输共用底部四 Tab；扫码页保持独立全屏。
- Android debug APK 已构建、安装并重启 SystemUI，真机确认四个 Tab、历史空态和传输空态正常显示。

## 当前验证结果

- `cargo check -p syncboard`：通过。
- Android `compileDebugKotlin`：通过。
- Android `assembleDebug`：通过。
- `node --check desktop/app/ui/app.js`：通过。
- `node --check desktop/app/ui/quick.js`：通过。
- `node scripts/version.mjs check`：通过。

## 尚未完成或需要重测

1. 持久历史重启恢复测试：
   - 前两次测试受单实例机制影响，实际写入了旧测试实例的数据目录。
   - 最后采用独立 `YUCLIP_DATA` 的测试尚未完成。
2. Quick Panel Enter 粘贴端到端测试：
   - 需要先固定一个明确的目标文本窗口，再确认 Quick Panel 恢复该窗口并成功粘贴。
3. Shift+Enter 只复制测试。
4. 图片历史真实写入、缩略图、重启恢复和 1 天清理测试。
5. Quick Panel 的 `Alt+V` 修改与冲突提示测试。
6. 常用片段 Snippet 数据模型和 UI。
7. 常用片段加密云兜底同步（局域网直连和墓碑已完成）。
8. AI 结果继续完善：超时取消、长结果打开完整窗口、真实供应商手工验收。
9. 手机四 Tab UI 继续完善：图片历史、传输取消/重试入口和设置页去重。
10. UI mock E2E harness、对比度测试和迁移夹具。
11. Windows `Win+V` 高级接管已完成首版代码，待发布回归。

### 自动粘贴测试说明

同权限窗口已验证 Enter 会粘贴回原文本域。若目标应用以管理员/高完整性运行，
普通权限进程无法模拟按键，这是 Windows UIPI 的安全边界。下一阶段应增加可检测提示：
内容已复制，但目标窗口权限更高，需要用户手动 Ctrl+V。

## 当前设备状态

- Windows 安装版：`0.6.14`，后台隐藏运行。
- 当前未提交桌面源码尚未生成/安装 Release。
- Android：`0.6.14 / versionCode 72`。
- 手机已安装包含手机控制直连修复的 APK，SystemUI 已重新加载。

## 恢复开发后的第一条命令

1. 完成常用片段加密云兜底和迁移/密钥恢复。
2. 增加 UIPI 高权限目标检测与用户提示。
3. 完成图片历史真实写入、重启恢复和 1 天清理测试。
4. 开始桌面主动 AI：供应商配置、总结、翻译、提问/改写。
5. 开始手机四 Tab UI。
