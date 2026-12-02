# ClipBridge 协议 v0 草案

面向「一端推送、一端确认」的最小可用协议。传输可选 TCP（局域网/中继）或 WSS（云端），载荷与会话层保持一致。

## 1. 分层

```
应用消息（JSON）        clip.text / clip.image / file.* / otp.code / ping …
──────────────────────────────────────────────────────────
记录层（加密）           u32 长度 | AES-256-GCM 密文（含消息类型与序号）
──────────────────────────────────────────────────────────
会话层                  握手 · 密钥派生 · 序号 · 心跳 · 重放窗口
──────────────────────────────────────────────────────────
传输层                  TCP（局域网直连）| WSS（云中继）
```

## 2. 帧格式

```
u32  payload_len       大端
u8[] payload           payload_len 字节
```

明文阶段（仅握手）：`payload` = UTF-8 JSON。
加密阶段：`payload` = `nonce(隐式: 方向 + u64 计数器) | AES-256-GCM(ciphertext, aad=len) | tag`。

- 两个方向各自维护 64 位单调递增计数器；`nonce = 4 字节 0 || 方向位 || 计数器`。
- 接收端维护重放窗口（默认 1024），超窗视为攻击并断开。

## 3. 握手

```
C → S  hello   { v: 1, devId, pubKey, nonce, caps: ["clip.text","clip.image","file","otp"] }
S → C  hello   { v: 1, devId, pubKey, nonce, caps }
双方  X25519(priv, peerPub) → HKDF-SHA256(salt=nonceC||nonceS, info="clipbridge-v1")
      → k_c2s, k_s2c, k_ack
```

- 首次配对走「6 位码 + 公钥指纹确认」，之后 `known` 列表内直接握手。
- `devId` = 公钥 SHA-256 前 16 字节的 base32。

## 4. 应用消息（JSON，加密后传输）

公共字段：`t` 类型、`id`（UUIDv7，幂等去重）、`ts`（毫秒）、`seq`（发送端逻辑序号，用于乱序重组）。

| 类型 | 方向 | 字段 | 说明 |
|------|------|------|------|
| `clip.text` | 双向 | `text`, `hash`, `sensitive` | ≤ 1 MiB UTF-8；`sensitive=true` 时对端可只提示不写入 |
| `clip.image` | 双向 | `mime`, `size`, `hash`, `dataRef` | 二进制另走 `blob` 通道（分块 256 KiB），≤ 20 MiB；**仅局域网** |
| `clip.clear` | 双向 | `id` | 请求对端清空剪贴板（配合验证码 N 秒清空） |
| `file.offer` | 双向 | `name`, `size`, `hash`, `mtime` | 先发元数据；**仅局域网**，relay 不转发 |
| `file.accept` | 双向 | `accept`, `offset` | 支持断点续传 |
| `file.chunk` | 双向 | `seq`, `data` | 256 KiB/块，sha256 校验 |
| `file.end` | 双向 | `hash` | 整文件校验 |
| `otp.code` | 手机 → 电脑 | `code`, `src`, `ttl` | `src` = sms/notification；`ttl` 秒后对端可清空 |
| `notify.push` | 双向 | `app`, `title`, `body`, `category`, `actions[]` | **仅用于弹通知，禁止写剪贴板**；手机通知→电脑弹窗（Windows Toast），电脑通知→手机状态栏；`category` 见 email.md |
| `mail.event` | 服务端 → 设备 | `account`, `category`, `summary`, `code`, `receivedAt` | 邮件摘要事件；验证码含 `code` |
| `transfer.unavailable` | 双向 | `reason`, `itemId` | 跨网时立即返回 `reason="not-on-lan"`，UI 明确提示，不超时等待 |
| `settings.sync` | 双向 | `scope`, `payload` | 通知白名单、AI 开关等设置的增量同步 |
| `ack` | 双向 | `for`（被确认的 id） | 可靠投递 |
| `nack` | 双向 | `for`, `reason` | 对端拒绝/失败 |
| `ping` / `pong` | 双向 | `ts` | 心跳，默认 90 s（WiFi 30 s） |
| `sync.request` | 双向 | `since` | 断线重连后请求增量 |
| `error` | 双向 | `code`, `msg` | 协议错误 |

## 5. 可靠性

- **至少一次 + 幂等**：发送端未收到 `ack` 前保留消息（内存队列 + 可选磁盘）；接收端按 `id` 去重。
- 顺序：同一设备对同一类型保持 `seq` 单调；乱序到达时缓存 200 ms 再投递。
- 回环抑制：写入剪贴板后记录 `hash + 本地剪贴板序列号/时间戳`，下一次变化命中则丢弃，不上行。
- 大对象：先 `offer`，对端 `accept` 后按块发送；中断记录 `offset`，续传从 `offset` 开始。

## 6. 限制

| 项 | 值 |
|----|----|
| 文本 | ≤ 1 MiB |
| 图片 | ≤ 20 MiB |
| 文件 | 单文件 ≤ 4 GiB（局域网） |
| 离线队列 | ≤ 50 条，≤ 7 天，仅文本 |
| 心跳 | 90 s（移动数据）/ 30 s（WiFi） |
| 空闲断开 | 3 × 心跳周期 |

## 7. 版本与兼容

- `v` 字段做协商；未知字段忽略；未知类型回 `nack{reason:"unsupported"}`。
- 协议变更需在此文件记录变更日志。
