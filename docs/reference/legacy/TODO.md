# TODO - 实现清单

## Phase 1: Relay Server (OpenWrt)

- [ ] 确认 OpenWrt 架构（`cat /etc/openwrt_release`）
- [ ] 编写 `relay/main.go`
- [ ] 交叉编译 Go 二进制
- [ ] 上传到路由器 `/usr/bin/clipboard-relay`
- [ ] 创建 `/etc/init.d/clipboard-relay` 启动脚本
- [ ] 生成 token
- [ ] 启用并启动服务
- [ ] 测试 WebSocket 连接

## Phase 2: Android LSPosed 模块

- [ ] 创建 Android 项目
- [ ] 实现 `ClipboardHook.java`
- [ ] 实现 `SyncManager.java`
- [ ] 实现 `WebSocketClient.java`
- [ ] 实现 `CryptoManager.java`
- [ ] 编写 `xposed_init`
- [ ] 编译 APK
- [ ] 安装到手机
- [ ] 在 LSPosed 中启用模块
- [ ] 设置作用域为 `系统框架`
- [ ] 配置 Relay 地址和 token
- [ ] 重启手机
- [ ] 测试手机复制 → 电脑粘贴

## Phase 3: Desktop Client

- [ ] 编写 `desktop/main.go`
- [ ] 编译桌面客户端
- [ ] 配置 Relay 地址和 token
- [ ] 测试电脑复制 → 手机粘贴
- [ ] 添加开机自启动

## Phase 4: 功能完善

- [ ] 支持图片同步
- [ ] 支持文件同步
- [ ] 添加通知提醒
- [ ] 添加配置界面
- [ ] 断线自动重连
- [ ] 断电恢复测试

## Phase 5: 安全加固

- [ ] Token 定期更换
- [ ] 端到端加密
- [ ] 日志脱敏
- [ ] 访问控制

## 已知问题

1. Android 版本差异需要适配
2. 厂商 ROM 可能有自定义实现
3. iOS 暂不支持（后续可考虑快捷指令）
4. 图片同步需要额外处理

## 测试用例

| 测试项 | 预期结果 | 状态 |
|--------|----------|------|
| 手机复制文本 → 电脑粘贴 | 成功同步 | ⏳ |
| 电脑复制文本 → 手机粘贴 | 成功同步 | ⏳ |
| 多设备同时连接 | 都能收到 | ⏳ |
| 断网重连 | 自动恢复 | ⏳ |
| 路由器重启 | 服务自动启动 | ⏳ |
| 大文本（>1MB） | 成功同步 | ⏳ |

---
*创建时间：2026-07-03*
