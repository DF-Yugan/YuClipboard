# Architecture - 详细架构设计

## 1. 系统架构图

```
┌─────────────────────────────────────────────────────────────────┐
│                        局域网 (192.168.1.0/24)                  │
│                                                                 │
│  ┌──────────────┐         ┌──────────────┐         ┌──────────┐ │
│  │   Android    │         │   OpenWrt    │         │ Desktop  │ │
│  │   Device     │         │   Router     │         │  PC      │ │
│  │              │         │              │         │          │ │
│  │ ┌──────────┐ │  WS     │ ┌──────────┐ │  WS     │ ┌──────┐ │ │
│  │ │ LSPosed  │─┼────────►│ │  Relay   │─┼────────►│ │Client│ │ │
│  │ │ Module   │ │         │ │  Server  │ │         │ │      │ │ │
│  │ └──────────┘ │         │ │  :8420   │ │         │ └──────┘ │ │
│  │              │         │ └──────────┘ │         │          │ │
│  │ ┌──────────┐ │         └──────────────┘         └──────────┘ │
│  │ │ Config   │ │                                               │
│  │ │   App    │ │                                               │
│  │ └──────────┘ │                                               │
│  └──────────────┘                                               │
└─────────────────────────────────────────────────────────────────┘
```

## 2. 组件详解

### 2.1 Android 端 - LSPosed 模块

**Hook 目标：** `android.content.ClipboardManager`

```java
// Hook 方法
ClipboardManager.setPrimaryClip(ClipData, String, int)  // 写入剪贴板
ClipboardManager.getPrimaryClip()                        // 读取剪贴板
ClipboardManager.addPrimaryClipChangedListener()          // 监听变化
```

**LSPosed 配置：**
- 作用域：`系统框架`（`android` 进程）
- 模式：全局 或 指定 App
- 需要 root 权限

**模块功能：**
1. Hook `setPrimaryClip()` 捕获剪贴板写入事件
2. 提取 ClipData 内容（文本/HTML/URI）
3. 通过 WebSocket 发送到 Relay
4. 接收远程剪贴板内容，写入本地剪贴板

**代码结构：**
```
android/module/
├── src/main/java/com/clipboard/sync/
│   ├── ClipboardHook.java          # Xposed Hook 入口
│   ├── SyncManager.java            # 同步管理器
│   ├── WebSocketClient.java        # WebSocket 客户端
│   ├── CryptoManager.java          # 加密管理
│   └── ClipboardData.java          # 剪贴板数据模型
├── src/main/res/
│   └── xposed_init                 # Xposed 模块声明
└── build.gradle
```

**Hook 代码示例：**
```java
public class ClipboardHook implements IXposedHookLoadPackage {

    @Override
    public void handleLoadPackage(XC_LoadPackage.LoadPackageParam lpparam) {
        if (!lpparam.packageName.equals("android")) return;

        // Hook setPrimaryClip
        XposedHelpers.findAndHookMethod(
            "com.android.server.clipboard.ClipboardService",
            lpparam.classLoader,
            "setPrimaryClip",
            ClipData.class, String.class, int.class,
            new XC_MethodHook() {
                @Override
                protected void afterHookedMethod(MethodHookParam param) {
                    ClipData clip = (ClipData) param.args[0];
                    String pkg = (String) param.args[1];

                    // 提取内容
                    if (clip != null && clip.getItemCount() > 0) {
                        CharSequence text = clip.getItemAt(0).getText();
                        if (text != null) {
                            SyncManager.onClipChanged(text.toString(), pkg);
                        }
                    }
                }
            }
        );
    }
}
```

### 2.2 Relay Server - OpenWrt 部署

**技术选择：** Go 静态编译

**为什么选 Go：**
- 交叉编译简单：`GOOS=linux GOARCH=mipsle`
- 静态二进制，无依赖
- 体积小（~3MB）
- 性能好，内存占用低（~5-10MB）

**支持的 OpenWrt 架构：**
```bash
# 常见架构
MIPS    → GOARCH=mips   GOMIPS=softfloat
MIPSLE  → GOARCH=mipsle GOMIPS=softfloat
ARM     → GOARCH=arm    GOARM=7
AARCH64 → GOARCH=arm64

# 查看架构
cat /etc/openwrt_release
opkg print-architecture
```

**交叉编译命令：**
```bash
# MIPSLE (最常见)
GOOS=linux GOARCH=mipsle GOMIPS=softfloat \
  CGO_ENABLED=0 go build -ldflags="-s -w" -o clipboard-relay main.go

# ARM
GOOS=linux GOARCH=arm GOARM=7 \
  CGO_ENABLED=0 go build -ldflags="-s -w" -o clipboard-relay main.go
```

**部署步骤：**
```bash
# 1. 上传
scp clipboard-relay root@192.168.1.1:/usr/bin/

# 2. SSH 到路由器
ssh root@192.168.1.1

# 3. 添加权限
chmod +x /usr/bin/clipboard-relay

# 4. 创建启动脚本
cat > /etc/init.d/clipboard-relay << 'EOF'
#!/bin/sh /etc/rc.common
START=99
STOP=10
USE_PROCD=1

start_service() {
    procd_open_instance
    procd_set_param command /usr/bin/clipboard-relay
    procd_set_param respawn
    procd_set_param stdout 1
    procd_set_param stderr 1
    procd_close_instance
}
EOF

# 5. 启用并启动
chmod +x /etc/init.d/clipboard-relay
/etc/init.d/clipboard-relay enable
/etc/init.d/clipboard-relay start
```

**Relay 核心代码：**
```go
package main

import (
    "log"
    "net/http"
    "sync"
    "github.com/gorilla/websocket"
)

type Client struct {
    conn       *websocket.Conn
    deviceID   string
    deviceType string  // "android" | "desktop"
    send       chan []byte
}

type Hub struct {
    clients    map[*Client]bool
    broadcast  chan []byte
    register   chan *Client
    unregister chan *Client
    mu         sync.RWMutex
    token      string  // 认证 token
}

func (h *Hub) run() {
    for {
        select {
        case client := <-h.register:
            h.mu.Lock()
            h.clients[client] = true
            h.mu.Unlock()
            log.Printf("[+] Connected: %s (%s)", client.deviceID, client.deviceType)

        case client := <-h.unregister:
            h.mu.Lock()
            delete(h.clients, client)
            close(client.send)
            h.mu.Unlock()

        case message := <-h.broadcast:
            h.mu.RLock()
            for client := range h.clients {
                select {
                case client.send <- message:
                default:
                    close(client.send)
                    delete(h.clients, client)
                }
            }
            h.mu.RUnlock()
        }
    }
}

func wsHandler(hub *Hub, w http.ResponseWriter, r *http.Request) {
    // Token 验证
    token := r.URL.Query().Get("token")
    if token != hub.token {
        http.Error(w, "Unauthorized", 401)
        return
    }

    conn, _ := upgrader.Upgrade(w, r, nil)
    deviceID := r.URL.Query().Get("id")
    deviceType := r.URL.Query().Get("type")

    client := &Client{
        conn:       conn,
        deviceID:   deviceID,
        deviceType: deviceType,
        send:       make(chan []byte, 256),
    }
    hub.register <- client

    go client.writePump()
    client.readPump()
}
```

### 2.3 Desktop Client

**技术选择：** Go 或 Python

**功能：**
1. 监听系统剪贴板变化
2. WebSocket 连接 Relay
3. 接收远程剪贴板内容，写入本地
4. 本地剪贴板变化时，发送到 Relay

**Go 实现（推荐）：**
```go
package main

import (
    "time"
    "github.com/atotto/clipboard"
    "github.com/gorilla/websocket"
)

func main() {
    // 连接 Relay
    conn, _ := websocket.Dial(
        "ws://192.168.1.1:8420/ws?id=desktop-pc&type=desktop&token=xxx",
        "",
        nil,
    )
    defer conn.Close()

    // 监听远程剪贴板
    go func() {
        for {
            _, msg, _ := conn.ReadMessage()
            // 写入本地剪贴板
            clipboard.WriteAll(string(msg))
        }
    }()

    // 监听本地剪贴板变化
    var lastClip string
    for {
        current, _ := clipboard.ReadAll()
        if current != lastClip && current != "" {
            lastClip = current
            conn.WriteMessage(websocket.TextMessage, []byte(current))
        }
        time.Sleep(500 * time.Millisecond)
    }
}
```

**Python 实现（备选）：**
```python
import websocket
import pyperclip
import threading
import json

class DesktopClient:
    def __init__(self, relay_url, device_id, token):
        self.relay_url = f"{relay_url}?id={device_id}&type=desktop&token={token}"
        self.last_clip = ""

    def on_message(self, ws, message):
        data = json.loads(message)
        if data["type"] == "clipboard":
            pyperclip.copy(data["content"])
            self.last_clip = data["content"]

    def watch_clipboard(self):
        while True:
            current = pyperclip.paste()
            if current != self.last_clip and current:
                self.last_clip = current
                msg = json.dumps({
                    "type": "clipboard",
                    "content": current
                })
                self.ws.send(msg)
            time.sleep(0.5)

    def run(self):
        self.ws = websocket.WebSocketApp(
            self.relay_url,
            on_message=self.on_message
        )
        threading.Thread(target=self.watch_clipboard).start()
        self.ws.run_forever()
```

## 3. 通信协议

### 消息格式（JSON）

```json
{
    "type": "clipboard",
    "deviceId": "pixel-7",
    "deviceType": "android",
    "timestamp": 1719900000000,
    "contentType": "text",
    "content": "要同步的文本内容",
    "checksum": "md5-hash"
}
```

### 消息类型

| type | 说明 | 方向 |
|------|------|------|
| `clipboard` | 剪贴板内容 | 双向 |
| `heartbeat` | 心跳包 | 双向 |
| `device_list` | 设备列表 | Server → Client |
| `sync_request` | 请求同步 | Client → Server |

### 连接流程

```
1. Client → Server: WebSocket 连接
   ws://192.168.1.1:8420/ws?id=pixel-7&type=android&token=xxx

2. Server → Client: 连接确认
   {"type":"connected","deviceId":"pixel-7"}

3. Client → Server: 剪贴板更新
   {"type":"clipboard","content":"hello world",...}

4. Server → 其他 Client: 广播
   {"type":"clipboard","content":"hello world",...}
```

## 4. 安全设计

### 4.1 Token 认证

```go
// 生成随机 token
token := generateToken(32) // 32 字符随机字符串

// 客户端连接时携带
ws://192.168.1.1:8420/ws?id=pixel-7&type=android&token=abc123...

// 服务端验证
if r.URL.Query().Get("token") != expectedToken {
    http.Error(w, "Unauthorized", 401)
    return
}
```

### 4.2 端到端加密（可选）

```go
// AES-256-GCM 加密
type CryptoManager struct {
    key []byte
}

func (c *CryptoManager) Encrypt(plaintext []byte) ([]byte, error) {
    block, _ := aes.NewCipher(c.key)
    gcm, _ := cipher.NewGCM(block)
    nonce := make([]byte, gcm.NonceSize())
    io.ReadFull(rand.Reader, nonce)
    return gcm.Seal(nonce, nonce, plaintext, nil), nil
}

func (c *CryptoManager) Decrypt(ciphertext []byte) ([]byte, error) {
    block, _ := aes.NewCipher(c.key)
    gcm, _ := cipher.NewGCM(block)
    nonceSize := gcm.NonceSize()
    nonce, ciphertext := ciphertext[:nonceSize], ciphertext[nonceSize:]
    return gcm.Open(nil, nonce, ciphertext, nil)
}
```

## 5. 部署清单

### OpenWrt

- [ ] 交叉编译 Go 二进制
- [ ] 上传到路由器 `/usr/bin/clipboard-relay`
- [ ] 创建 `/etc/init.d/clipboard-relay` 启动脚本
- [ ] 启用并启动服务
- [ ] 生成 token 并记录

### Android

- [ ] 安装 LSPosed 框架
- [ ] 编译 Xposed 模块 APK
- [ ] 在 LSPosed 中启用模块
- [ ] 设置作用域为 `系统框架`
- [ ] 配置 Relay 地址和 token
- [ ] 重启手机或重启 SystemUI

### Desktop

- [ ] 编译桌面客户端
- [ ] 配置 Relay 地址和 token
- [ ] 开机自启动

## 6. 测试验证

### 功能测试

1. 手机复制文本 → 电脑粘贴
2. 电脑复制文本 → 手机粘贴
3. 多设备同时连接
4. 断网重连
5. 路由器重启后服务自动恢复

### 性能测试

- 延迟：< 100ms（局域网）
- 吞吐：支持大文本（>1MB）
- 稳定性：24 小时无断连

## 7. 已知限制

| 问题 | 说明 | 解决方案 |
|------|------|----------|
| Android 版本差异 | 不同版本 ClipboardService 类名不同 | 适配多版本 Hook 点 |
| 厂商 ROM | MIUI/ColorOS 可能有自定义实现 | 测试主流 ROM |
| iOS 不支持 | 无 LSPosed 等价机制 | 后续可考虑快捷指令 |
| 图片同步 | 剪贴板图片需要额外处理 | 先支持文本，图片后续 |
| 公网访问 | 当前仅支持局域网 | 可加 frp/ngrok 穿透 |

---
*创建时间：2026-07-03*
