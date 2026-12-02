# 云端中继、AI 摘要与 QQ 邮件接入（实施规格 v1）

> 状态：已与需求方确认方向，尚未开工。本文是给实现者（人或 AI）的完整施工图。
> 日期：2026-12-02。相关 ADR 待补：`decisions.md` 追加 ADR-0022。

## 0. 已确认的产品决定

| 编号 | 决定 |
| --- | --- |
| D1 | 服务器复用阿里云上海 `8.159.140.16`（2C2G，Ubuntu），不新购机器 |
| D2 | 域名 `df-yugan.online`，新增三个子域：`api.`（REST）、`relay.`（WSS）、`status.`（监控/绑定码），A 记录已指向该 IP |
| D3 | 中继**只传文字**（`clip.text` + 控制帧）；图片、文件一律拒绝，客户端提示「图片/文件仅局域网」 |
| D4 | AI 摘要使用服务器统一 DeepSeek key，客户端不填 key |
| D5 | 摘要范围＝**手机全部通知**，客户端可按 App 单独开关 |
| D6 | 每条通知的**摘要**留存；**原文不存库**（D6a：不提供保存原文的开关） |
| D7 | 邮件只用 QQ 邮箱，账号与授权码配置在**服务器**；客户端只填一次授权码 |
| D8 | 手机通知**只推电脑**，不回推手机；邮件通知**推电脑和手机** |
| D9 | 除验证码外一律以**通知**形式呈现，不写剪贴板；只有 `category=verification` 才把验证码写进两端剪贴板 |
| D10 | 历史留存天数在客户端设置页可改，支持手动清理；服务器每小时清理 |
| D11 | 邮件通知不需要「打开邮件」深链 |

## 1. 现状与前提

### 1.1 仓库

- 本地：`E:\Vibe Coding\clipbridge`
- 远端：`ssh://git@ssh.github.com:443/DF-Yugan/YuClipboard.git`（`origin/main`）
- 最近提交：`beb65f9`（全局快捷键）、`1d98dc3`（NSIS 安装包）、`3419337`、`424053c`、`b3b5500`、`009bc1e`
- 工作区仅 `desktop/Cargo.lock` 未提交（快捷键依赖）

### 1.2 已有组件

| 组件 | 位置 | 说明 |
| --- | --- | --- |
| 桌面核心 | `desktop/core/` | 引擎、协议、配对、历史（内存）、文件、os 操作 |
| 桌面壳 | `desktop/app/` | Tauri 2 + 原生 UI（`app/ui/index.html` + `app.js`），托盘、快捷键、scrcpy 投屏 |
| 安卓 App | `android/app/` | Kotlin + Compose，包名 `app.syncboard`，v0.4.3，release 3.79 MB |
| LSPosed 模块 | `android/app/src/main/java/app/syncboard/xposed/` | 入口 `Module.kt`；SystemUI 里跑引擎、写剪贴板、设备控制 |
| 文档 | `docs/` | `protocol-syncboard.md`（协议权威）、`decisions.md`、`architecture.md`、`HANDOFF.md` |

### 1.3 现有网络事实

- 协议端口 **53317**（TCP，JSON 帧，帧长前缀 u32），配对码 / 二维码 / adb 三条配对路径。
- 手机：Redmi K80 Pro（`24122RKC7C`，Android 17 / SDK 37，LSPosed 2.1.0），Wi-Fi `192.168.31.182`。
- 电脑：`192.168.0.121`（有线），与手机不同 /24，mDNS 不通 ⇒ 局域网直连只在同一子网可用。
- 已实现：文字双向、图片双向（手机本地 `files/clip` 缓存，3 天/300 MB 可配）、截屏自动转发、设备控制（模块执行）、投屏、全局快捷键 `Alt+C`。

### 1.4 服务器现状（`E:\aliyun\AGENTS.md`、`PROJECT-HANDOFF.md`）

- `8.159.140.16`，nginx 占用 443；现有服务：

| 路径/端口 | 内容 |
| --- | --- |
| `/` | 静态博客 |
| `/admin` → `127.0.0.1:8091` | 音乐后台 |
| `/cover-api/` → `127.0.0.1:8092` | 封面任务队列 |
| `/relay/` → `127.0.0.1:8093` | 共享对话 + 文件中转 |

- 密钥在 `/etc/*.env`，不写进文档；SSH key 在 `E:\Aliyun\aliyun_sh`（用前复制到 Temp 并 `icacls` 收权）。
- 本机 curl 测 443 会因 Windows schannel 返回 `000`，**用 `python -c "import urllib.request;..."` 验证**。

## 2. 目标架构

```
手机(NotifListener) ──POST /v1/notif──►  api.df-yugan.online ──┐
                                                          │ AI 摘要(DeepSeek)
QQ 邮箱 ──IMAP IDLE(服务器)──►  mail 模块 ──────────────────┤
                                                          ▼
                                                     SQLite(摘要/设备/队列)
                                                          │
                     ┌──────────── 推送 ─────────────────┤
                     ▼                                    ▼
             电脑(WSS 长连)                          手机(WSS 长连)
             toast + 历史                          仅邮件类 + 验证码
```

- **服务器**：一个 Rust 二进制 `clip-server`（axum + tokio + rusqlite + rustls 由 nginx 终止 TLS），模块：`relay` / `notif` / `ai` / `mail` / `store`。
- **局域网**仍走现有 53317 直连；服务器是兜底通道，客户端按「直连优先 → 中继」选择。
- **发现**（同子网）按需组播，与服务器无关（见 §12.4）。

## 3. 设备身份与绑定

- 每台设备首次启用服务器功能时生成 **Ed25519** 密钥对（Android 用 Keystore，桌面用文件 + DPAPI 保护），私钥不出设备。
- 绑定流程（无账号体系，家庭内使用）：
  1. `status.df-yugan.online` 页面显示 **6 位一次性绑定码**（服务器 `ENROLL_CODE`，10 分钟轮换，或固定值由运维设置）。
  2. 设备端「服务器」页输入绑定码 → `POST /v1/enroll`。
  3. 服务器登记 `device_id / pubkey / platform / name`，返回 `account_id`（单账户，固定 `home`）。
- 之后所有请求带签名头：

```
X-Device: <device_id>
X-Ts: <unix_ms>
X-Nonce: <16B b64url>
X-Sig: b64url(Ed25519(sk, METHOD "\n" path "\n" X-Ts "\n" X-Nonce "\n" sha256(body)))
```

- 服务器校验：`|now - X-Ts| <= 300s`、nonce 未用过（内存 LRU 10 分钟）、签名正确。
- WSS 在握手的 query 里带 `device`，第一帧 `{"t":"auth","ts","nonce","sig"}` 同样规则（body 为空串的 sha256）。

## 4. 中继协议（`relay.df-yugan.online/ws`）

### 4.1 帧封装

复用局域网协议的消息体，外面加一层路由：

```json
// 上行（设备→服务器）
{"t":"route","to":["dev_abc"],"frame":{"t":"clip.text","id":"...","hash":"...","text":"..."}}
// 下行（服务器→设备）
{"t":"route","from":"dev_xyz","frame":{"t":"clip.text",...}}
// 服务器通知（非剪贴板）
{"t":"push","kind":"notif","data":{"id":123,"app":"微信","category":"verification","summary":"...","code":"123456","ts":...}}
// 控制
{"t":"ping"} / {"t":"pong"} / {"t":"ack","id":"..."}
```

### 4.2 允许的帧类型（白名单）

`clip.text`、`ping/pong`、`ack`。其余（`clip.image`、`file.*`、`fs.*`、`pair*`）返回：

```json
{"t":"error","code":"text_only","message":"中继仅支持文字，图片与文件请在局域网内传输"}
```

### 4.3 离线队列

- 每个目标设备保留 `clip.text` / `push` 各 **500 条或 7 天**，先到先删。
- 设备重连后按序补发，客户端回 `ack` 后删除；未 ack 的下次再发（最多 3 次，之后丢弃并记日志）。

### 4.4 客户端行为

- 服务器设置开启后建立 WSS，指数退避 2s→60s，心跳 30s，断线 60s 未恢复转「离线」。
- 剪贴板发送选择：直连在线 → 直连；否则中继开 → 中继；都没有 → 本地提示「对方不在线」。
- 收到中继文字 → 与局域网同样的去重（`last` 哈希）→ 写剪贴板 + 历史。

## 5. 手机通知上报与 AI 摘要

### 5.1 上报

`NotifListener`（`android/.../daemon/NotifListener.kt`，已有）在收到通知时：

1. 按本机白名单过滤（设置页「AI 摘要 → 应用」）。
2. 组装并异步发（失败重试 3 次，指数退避，成功后落本地小队列直到超时）：

```json
POST /v1/notif
{"device":"dev_x","app":"微信","package":"com.tencent.mm",
 "title":"张三","text":"验证码 123456，5 分钟内有效","ts":1764...}
```

3. 服务器限流：每设备 30 条/分钟；`text` 截断 2000 字符；同 `sha256(app|title|text)` 60 秒内去重。

### 5.2 摘要

- 提示词：`/opt/clip-server/prompts/summarize.txt`（源文件 `E:\Vibe Coding\MailAssist\shared\prompts\extract_code.txt` 改造），输出：

```json
{"category":"verification|promotion|ad|notification|social|update|spam|other",
 "summary":"不超过 20 字的中文摘要",
 "code":"4-8 位纯数字，或 null"}
```

- 规则：`code` 只能来自正文里独立的数字串，不从 URL、订单号、时间、金额里取；拿不准就 `null`。
- DeepSeek：`deepseek-chat`、`temperature 0.1`、`max_tokens 200`、超时 8s；失败重试 1 次后走本地正则兜底（`\b\d{4,8}\b` 且上下文含「验证码/code」），再失败按原文截断 40 字作为摘要。
- 缓存：`sha256(text)` → 结果，7 天；命中直接返回。
- 成本估算：200 条/天 × ~120 tokens ≈ 24k tokens/天，可忽略。

### 5.3 推送

- `category=verification` → 给电脑推 `push{kind:"notif"}` + 一条 `clip.text{text:"123456", sensitive:true}`。
- 其他分类 → 只推 `push{kind:"notif"}` 给电脑。
- 手机不接收自己上报的通知（D8）。

## 6. QQ 邮件接入（服务器侧）

- `imap.qq.com:993`，SSL，账号 `MAIL_USER`（QQ 邮箱地址），密码为 QQ 邮箱「授权码」，AES-GCM 加密后存 `settings` 表，密钥由 `CLIP_SECRET` 派生。
- 启动后 `IMAP IDLE` 常连；断开 5s 重连；每 10 分钟 `NOOP` 保活。
- 解析：`mail-parser` 取 `Message-ID / From / Subject / text_body`，正文截断 4000 字符，忽略附件（v1）。
- 去重：`mail_seen(message_id)`。
- 处理：AI 摘要（同上提示词）→ 落库 `kind='mail'` → 推送给**所有在线设备（电脑+手机）**；`category=verification` 时同样下发 `clip.text` 到两端。
- 客户端只负责展示通知与写剪贴板，不参与收信。
- QQ 邮箱需在设置里开启 IMAP 服务并生成授权码（文档 `docs/email.md` 可补充步骤截图）。

## 7. 推送路由总表

| 来源 | 电脑 | 手机 | 形式 | 写剪贴板 |
| --- | --- | --- | --- | --- |
| 手机通知（非验证码） | ✅ | ❌ | 系统通知 | ❌ |
| 手机通知（验证码） | ✅ | ❌ | 通知 + 剪贴板 | ✅ 电脑 |
| 邮件（非验证码） | ✅ | ✅ | 系统通知 | ❌ |
| 邮件（验证码） | ✅ | ✅ | 通知 + 剪贴板 | ✅ 两端 |
| 局域网文字 | ✅ | ✅ | 剪贴板 | ✅（现状） |
| 中继文字 | 对端 | 对端 | 剪贴板 | ✅ |

- 电脑通知用现有 `notify.rs`（tauri 通知插件），点击打开面板历史。
- 手机通知用 App 的 `NotificationCompat`，验证码类可长按复制；写剪贴板走模块命令 `app.syncboard.SET_CLIP`，App 被杀也能生效。

## 8. 存储模型（SQLite）

```sql
CREATE TABLE devices (
  id TEXT PRIMARY KEY, name TEXT, platform TEXT, pubkey TEXT,
  account TEXT NOT NULL DEFAULT 'home', created_at INTEGER, last_seen INTEGER);

CREATE TABLE notifications (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  device TEXT, kind TEXT,            -- notif | mail
  app TEXT, package TEXT,
  category TEXT, summary TEXT, code TEXT,
  ts INTEGER, created_at INTEGER);

CREATE TABLE ai_cache (
  hash TEXT PRIMARY KEY, result TEXT, created_at INTEGER);

CREATE TABLE mail_seen (
  message_id TEXT PRIMARY KEY, ts INTEGER);

CREATE TABLE offline (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  device TEXT, payload TEXT, created_at INTEGER, tries INTEGER DEFAULT 0);

CREATE TABLE settings (
  k TEXT PRIMARY KEY, v TEXT);       -- mail_user / mail_pass_enc / retention_days / enroll_code
```

- `notifications` **不含原文**（D6）；`summary` 最长 60 字，`code` 可为空。
- 留存：`retention_days`（1/3/7/30/90/0=永久，默认 30）每小时清理一次 `notifications where created_at < now - N*86400`。
- 备份：每天 03:10 `sqlite3 state.db ".backup /var/backups/clip-server/state-$(date +%F).db"`，保留 7 份。

## 9. HTTP API

| 方法 | 路径 | 用途 |
| --- | --- | --- |
| POST | `/v1/enroll` | 绑定设备（带 `X-Enroll-Code`） |
| POST | `/v1/notif` | 手机通知上报（返回摘要） |
| GET | `/v1/history?before=&limit=` | 历史（摘要） |
| POST | `/v1/history/clear` | 手动清理 |
| GET | `/v1/settings` / POST | 留存天数、邮件账号状态 |
| POST | `/v1/mail/test` | 测试 IMAP 登录 |
| POST | `/v1/mail/pass` | 写入授权码（只写不读） |
| GET | `/healthz` | 存活 + 队列长度（匿名） |

请求/响应统一 `{"ok":true,"data":...}` / `{"ok":false,"error":{"code","message"}}`。

## 10. 服务器部署

```
/opt/clip-server/
  clip-server            # 二进制
  prompts/summarize.txt
/var/lib/clip-server/state.db
/etc/clip-server.env     # DEEPSEEK_API_KEY, CLIP_SECRET, ENROLL_CODE, MAIL_USER
```

- `systemd`：`clip-server.service`（`User=clip`, `Restart=always`, `MemoryMax=256M`, `DynamicUser=no`）。
- 8094 只绑 `127.0.0.1`；`ufw` 只放 443（其余沿用现状）。
- nginx（新增三个 server 块，或并入现有 vhost 的 `server_name`）：

```nginx
server {
  server_name api.df-yugan.online;
  location / { proxy_pass http://127.0.0.1:8094; proxy_set_header X-Real-IP $remote_addr; }
  location /healthz { proxy_pass http://127.0.0.1:8094/healthz; access_log off; }
}
server {
  server_name relay.df-yugan.online;
  location /ws {
    proxy_pass http://127.0.0.1:8094;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_read_timeout 3600s;
  }
}
server {
  server_name status.df-yugan.online;
  location / { proxy_pass http://127.0.0.1:8094; }
}
```

- 证书：`certbot --nginx -d api.df-yugan.online -d relay.df-yugan.online -d status.df-yugan.online`，续期沿用现有 timer。
- 部署后验证顺序：`systemctl status` → `python urllib https://status.df-yugan.online/healthz` → WSS 用 `wscat` 或 `python websockets` 测 → 手机/电脑绑定。
- **不得触碰** 8091/8092/8093 与现有 `server` 配置块；改 nginx 前 `cp` 备份并 `nginx -t`。

## 11. 桌面端改造

- 设置页新增三组：**服务器**（绑定状态/三域连通/通道/留存天数/清理历史）、**AI 摘要**（开关、按 App 开关同步自手机、每日上限）、**邮件**（QQ 地址、授权码、测试连接、开关）。
- 新模块 `desktop/core/src/cloud.rs`：WSS 客户端（`tokio-tungstenite` + rustls）、签名、重连、队列、`send_clip` 通道选择。
- 引擎发送逻辑：`send_clip` 在无局域网会话且 `settings.cloud_enabled` 时走中继（复制一份到 cloud 队列）。
- 通知：收到 `push` → `notification` + 写入历史（新增 `history` 落盘见旧待办）。
- 电脑收到的验证码：自动写剪贴板（设置可关），并在托盘气泡提示「验证码已复制」。

## 12. 安卓端改造

1. **服务器页**：绑定码输入、绑定状态、通道、退出绑定。
2. **AI 摘要页**：总开关、按 App 列表（`NotificationListenerService.getActiveNotifications` 的应用合集）、每日上限、失败回退。
3. **邮件页**：QQ 地址 + 授权码 + 测试；状态显示由服务器返回。
4. **NotifListener**：白名单 + 上报（正文截断 2000）+ 本地重试队列（`filesDir/notif-queue`，上限 200 条）。
5. **剪贴板写**：新增模块命令 `SET_CLIP`（文字/验证码），App 端 `DeviceClient` 发广播，模块执行 `ClipboardManager.setPrimaryClip`。
6. **历史页**（顺带做）：列表来自服务器 `GET /v1/history`，下拉刷新，长按复制/删除。
7. **网络**：中继连接放前台服务（已有 `LsposedSyncService`），心跳 30s；WSS 断线只在网络可用时重连。

### 12.4 局域网按需发现（独立于服务器，P4）

- 打开「添加设备」面板才启动：UDP 组播 `224.0.0.171:53319`，TTL=1，每网卡 `join_multicast_v4`，过滤自己 `fingerprint`。
- 公告：`{"v":1,"id","name","platform","port":53317}`，连发 3 次（100/500/2000 ms）；关闭面板立即停止。
- 收到公告 → TCP `hello` 探测确认 → 列表显示「配对」；配对准入仍用 6 位码（`pair_code` 路径，桌面弹确认）。
- 组播不可用时，「手动扫描本网段」按钮做 /24 并发探测（默认不自动扫）。

## 13. 安全与隐私

- 设备密钥/签名（§3）；服务器到客户端全 TLS；8094 闭环。
- 中继文本加密？**现状为 TLS 传输，服务器可见明文**（AI 摘要必然要读）——文档与设置页明确告知；不做端到端（否则摘要无法在服务器完成）。
- 原文不落库；日志只打摘要 id / 设备 / 长度，不打正文。
- QQ 授权码加密存库，接口只写不读，日志脱敏。
- 限流：`/v1/notif` 30/min/设备；`/v1/mail/test` 5/min；`/v1/enroll` 5/min/IP。

## 14. 验收标准

1. 手机收到验证码短信 → 3 秒内电脑弹通知且剪贴板已是验证码。
2. 手机微信消息 → 电脑弹摘要通知，剪贴板**不变**。
3. 邮件到达 → 10 秒内电脑与手机同时弹通知；验证码类同时进两端剪贴板。
4. 断开 Wi-Fi 用移动网络 → WSS 自动重连（<5s），离线通知在重连后补发。
5. 历史页显示摘要，按留存天数自动消失；「手动清理」后为 0；DB 中无原文。
6. 中继收到 `clip.image` → 回 `text_only`，客户端提示且不重试。
7. 服务器常驻内存 < 60 MB，CPU 空闲 < 2%；桌面常驻增量 < 10 MB。
8. 现有 8091/8092/8093 与博客不受影响（回归：`/`、`/admin`、`/cover-api/health`、`/relay/`）。

## 15. 里程碑

| 阶段 | 内容 | 预估 |
| --- | --- | --- |
| P1 | 服务器骨架：clip-server 空壳 + nginx 三域 + systemd + enroll + healthz | 0.5 天 |
| P2 | 手机通知→电脑推送 + 验证码剪贴板 + 历史/留存/清理 | 1 天 |
| P3 | QQ 邮件 IMAP IDLE + 双端推送 | 1 天 |
| P4 | 局域网按需发现 + 两台电脑配对 + 设备列表通用化 | 1 天 |
| P5 | 收尾：安装包/更新、文档、回归测试 | 0.5 天 |

## 16. 不做的范围

- 图片/文件走中继；账号体系与多用户；Web 端；FCM 推送；邮件附件解析；E2E 加密。
- 不回推手机自身通知（D8）；不做「打开邮件」深链（D11）；不存原文（D6）。

## 17. 风险

| 风险 | 应对 |
| --- | --- |
| QQ IMAP IDLE 掉线 | 5s 重连 + 10 分钟 NOOP + 每小时全量 `SEARCH UNSEEN` 兜底 |
| 授权码失效 | `/v1/mail/test` + 状态页红色标记 + 客户端提示重填 |
| DeepSeek 超时/限流 | 8s 超时、1 次重试、正则兜底、缓存 |
| nginx WS 升级失败 | `proxy_http_version 1.1` + `Upgrade` 头，部署前 `nginx -t`，先 curl 101 验证 |
| 证书续期 | certbot timer 已有；`status` 页展示到期天数 |
| 服务器内存 2G | `MemoryMax=256M`，SQLite 单连接，图片不经服务器 |
