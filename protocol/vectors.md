# 协议测试向量（v0）

实现两端时先对齐这里的字节，再写业务。所有 JSON 均为 **紧凑格式**（无空格），键顺序即示例顺序。

## 1. 握手 hello（明文）

设备 A（Windows）：

```json
{"v":1,"devId":"K3F9Q2M7R4T1","pubKey":"<32 字节 X25519 公钥，base64url 无填充>","nonce":"<16 字节随机，base64url>","caps":["clip.text","clip.image","file","otp"]}
```

设备 B（Android）：

```json
{"v":1,"devId":"W8N2C5V6H0J3","pubKey":"<base64url>","nonce":"<base64url>","caps":["clip.text","clip.image","file","otp"]}
```

派生：

```
shared = X25519(privA, pubB)          # 32 字节
salt   = nonceA || nonceB             # 32 字节，按 devId 字典序决定谁前谁后
okm    = HKDF-SHA256(ikm=shared, salt=salt, info="clipbridge-v1", len=96)
k_c2s  = okm[0:32]                    # 小 devId -> 大 devId
k_s2c  = okm[32:64]
k_token= okm[64:96]                   # 可选：会话内挑战应答
```

方向约定：`devId` 字符串字典序小者固定为「c2s」发送方，保证两端算出一致。

## 2. 明文帧

载荷：

```
{"t":"clip.text","id":"01J8Z0","text":"hi"}
```

43 字节，帧 = 长度前缀 + 载荷：

```
0000002b 7b2274223a22636c69702e74657874222c226964223a2230314a385a30222c2274657874223a226869227d
```

## 3. 加密帧

```
nonce   = 4 字节 0x00 || 方向字节(0x01=c2s, 0x02=s2c) || u64 计数器（大端）
aad     = 帧内明文的 4 字节长度前缀
payload = AES-256-GCM(k, nonce, plaintext=JSON, aad).密文 || tag(16)
帧      = u32 len(payload) || payload
```

- 计数器从 0 开始，每帧 +1，两端各自维护接收窗口。
- 重放：窗口外的计数器直接断开并记录安全事件。

## 4. 消息样例

`clip.text`（带敏感标记）：

```json
{"t":"clip.text","id":"01J8Z1","ts":1796200000000,"seq":12,"hash":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08","text":"hello","sensitive":false}
```

`otp.code`：

```json
{"t":"otp.code","id":"01J8Z2","ts":1796200001000,"code":"123456","src":"notification","app":"com.example.bank","ttl":60}
```

`ack`：

```json
{"t":"ack","id":"01J8Z3","ts":1796200001100,"for":"01J8Z1"}
```

## 5. 自检清单

两端实现后，用同一个 `id` 连发两次 `clip.text`，接收端应只投递一次（幂等）；断开重连后重发，仍只投递一次。
