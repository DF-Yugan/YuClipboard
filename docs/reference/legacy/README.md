# Clipboard Sync - 跨设备剪贴板同步工具

## 项目概述

实现手机与电脑之间的剪贴板实时同步，基于局域网 WebSocket 通信，中转服务部署在 OpenWrt 路由器上。

## 架构设计

```
┌──────────┐   局域网    ┌──────────────┐   局域网    ┌──────────┐
│ Android  │ ◄─────────► │  OpenWrt 路由 │ ◄─────────► │ Desktop  │
│ LSPosed  │  WebSocket  │  Relay 服务   │  WebSocket  │ Client   │
└──────────┘             └──────────────┘             └──────────┘
                          IP: 192.168.1.1
                          端口: 8420
```

## 技术栈

| 端 | 技术方案 |
|---|---------|
| **Android** | LSPosed Xposed 模块 + Root |
| **Desktop** | Go / Python（跨平台） |
| **Relay** | Go 静态编译二进制（部署到 OpenWrt） |
| **通信** | WebSocket（局域网直连） |

## 目录结构

```
clipboard-sync/
├── README.md                 # 本文件
├── architecture.md           # 架构详细设计
├── android/                  # Android 端
│   ├── module/               # LSPosed Xposed 模块
│   │   └── ClipboardHook.java
│   └── app/                  # 配置/管理 App
├── relay/                    # 中转服务（OpenWrt）
│   └── main.go               # WebSocket Relay
├── desktop/                  # 电脑端
│   └── client.py             # 桌面客户端
└── protocol/                 # 通信协议定义
    └── message-format.md
```

## 核心流程

1. **手机复制文本** → LSPosed Hook `ClipboardManager.setPrimaryClip()` 触发
2. **发送到 Relay** → WebSocket 推送到 `ws://192.168.1.1:8420/ws`
3. **Relay 广播** → 转发给所有已连接的设备
4. **Desktop 接收** → 写入系统剪贴板
5. **粘贴** → `Ctrl+V` 即可使用

## 关键设计决策

### 为什么用 LSPosed？
- Android 13+ 后台无法读取剪贴板，普通 App 做不到
- LSPosed Hook 系统进程，可监听任意 App 的剪贴板操作
- Root 模式下免保活，随系统进程运行

### 为什么用 OpenWrt 做 Relay？
- 路由器 24 小时开机，天然服务器
- 不依赖外部云服务，隐私性好
- 不需要公网 IP / 域名
- Go 静态编译，二进制约 3MB，无依赖

### 为什么用 WebSocket？
- 实时双向通信，延迟低
- 局域网内无需 TLS（可选）
- 移动端和桌面端都有成熟的 WebSocket 库

## 安全设计

- **Token 认证**：连接时携带 secret token，防止局域网内其他人连接
- **端到端加密**（可选）：AES-256 加密剪贴板内容，服务端只做中转
- **本地优先**：同局域网时直连，数据不出路由器

## 参考项目

- CopyQ（桌面端剪贴板管理）
- KDE Connect（局域网设备互联）
- LSPosed（Xposed 模块框架）

---
*创建时间：2026-07-03*
