# YSync 下一大版本开发进度

暂停时间：2026-12-04

## Git 状态

- 分支：`main`
- 最近提交：`61ac24c build: add shared version and release checks`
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
- 端到端“在记事本中粘贴回原窗口”尚未得到确定性验证；一次测试受窗口焦点影响，结果不可信。

### 1 天持久历史

- `ClipSync` 已从纯内存文本历史扩展为：
  - 最多 30 条、最长 1 天。
  - 文本和图片。
  - 文本最多 20,000 字符。
  - 图片原图保存在私有 `clip-history/image-<id>.png`。
  - UI 使用数据 URL 缩略图，不加载原图。
  - 历史索引 `history.json`。
  - 超时、超量和重复项自动清理对应图片。
  - 图片去重使用内容哈希。
- 新增 `clip_recopy_id` 和 `quick_activate`。
- 主窗口历史页面已支持图片缩略图和新 ID 复制。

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
7. 常用片段局域网优先、加密云兜底同步。
8. AI 总结、翻译、提问/改写。
9. 手机四 Tab UI：首页、历史、传输、设置。
10. UI mock E2E harness、对比度测试和迁移夹具。

## 当前设备状态

- Windows 安装版：`0.6.14`，后台隐藏运行。
- 当前未提交桌面源码尚未生成/安装 Release。
- Android：`0.6.14 / versionCode 72`。
- 手机已安装包含手机控制直连修复的 APK，SystemUI 已重新加载。

## 恢复开发后的第一条命令

1. 检查本文件列出的未提交代码。
2. 结束所有旧 `syncboard` 测试实例。
3. 使用单一进程和独立 `YUCLIP_DATA` 完成持久历史与 Quick Panel 回归。
4. 验证通过后再提交 Quick Panel/历史/手机控制这一阶段。
