# YSync 可见品牌与兼容迁移

基线：`870acff`

## 目标

把用户能看到的旧名称统一为 `YSync`，同时保留 0.x 已安装版本依赖的内部标识，确保现有配对、升级、通知和协议继续工作。

## 本轮范围

- [x] 桌面窗口标题、主界面、文件管理器和状态文案
- [x] 桌面托盘提示、系统通知显示名和测试通知
- [x] Explorer「发送到」快捷方式和安装器显示名
- [x] Android App label、快捷设置磁贴、通知和服务文案
- [x] Android 共享菜单与权限确认等用户可见文案
- [x] 新图片相册改为 `Pictures/YSync`
- [x] 启动时把 `Pictures/SyncBoard` 的 MediaStore 条目迁移到 `Pictures/YSync`
- [x] 迁移后在新相册执行像素去重和保留期清理
- [x] 清理更早的 `Pictures/YuClipboard` 继承数据
- [x] 「立即清理电脑图片」同时清除新旧相册，防止迁移残留

## 保持兼容

以下标识本轮不改，避免破坏已安装版本的配对、更新、通知和系统集成：

- Android 包名与 namespace：`app.syncboard`
- 桌面 Tauri identifier：`app.syncboard.desktop`
- 配置目录：`%APPDATA%\SyncBoard`
- 桌面安装目录、可执行文件名和 Windows 通知 AUMID
- 设备 ID、协议 magic、`syncboard://` URI、adapter/provider authority
- 文件接收目录：`Download/SyncBoard`
- Android daemon、日志和内部状态目录

这些名称可以在后续单独设计迁移，不与本次可见品牌混在一起。

## 相册迁移规则

1. Android 引擎启动时先迁移 `Pictures/SyncBoard/` 下的旧 MediaStore 条目。
2. 迁移使用原条目的 Content URI，尽量保留时间、名称和媒体库身份。
3. 迁移完成后在 `Pictures/YSync/` 执行像素去重和保留期清理。
4. 新收到的截图、剪贴板图片和 SystemUI 图片写入 `Pictures/YSync/`。
5. 如果旧条目迁移失败，保留原条目，不做破坏性删除；立即清理仍可覆盖两个相册。

## 回归检查

- 旧版 Android 升级后，旧相册图片出现在 `Pictures/YSync`
- 新截图只进入 `Pictures/YSync`
- 电脑剪贴板图片在相册中只有一条，不再额外生成固定名副本
- 编码不同但像素相同的图片仍只保留一条
- 「立即清理电脑图片」清空新旧相册和私有缓存
- Windows 通知、托盘和快捷方式显示 `YSync`
- 已配对设备升级后仍可连接，配置与设备 ID 不变
