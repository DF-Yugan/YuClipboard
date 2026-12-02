# 邮件 + 通知同步设计（YuClipboard）

参考实现：`MailAssist`（Tauri 2.0 + Rust，IMAP IDLE + OpenAI 兼容 LLM，prompt 在 `MailAssist/shared/prompts/extract_code.txt`，调用在 `MailAssist/pc/src-tauri/src/{imap,llm}.rs`）。本设计保留其「IMAP IDLE → 规则/AI 提取 → 结构化事件 → 通知」主干，改为服务端常驻。

## 1. 组件

```
IMAP（QQ / Gmail）
   │ IDLE 推送（服务端常驻，断线 5s 重连）
   ▼
mail-worker（Rust，独立进程或 relay 内模块）
   ├─ 解析 MIME → 纯文本（mail-parser + html2text）
   ├─ 规则引擎（验证码/账单/快递/会议…）→ 命中即产出事件
   ├─ AI 兜底（OpenAI 兼容 /v1/chat/completions，JSON 输出）
   └─ 产出 EmailEvent → 写库 + 经 WSS 推给在线设备
   ▼
postgres：mail_accounts（凭据密文、last_uid）、mail_events（摘要/分类/验证码）
   ▼
设备：手机通知 + 电脑托盘；验证码可一键进剪贴板
```

## 2. 账号与凭据

| 邮箱 | 认证方式 | 备注 |
|------|----------|------|
| QQ | 授权码（设置 → 账户 → 开启 IMAP 后生成） | `imap.qq.com:993` SSL |
| Gmail | 应用专用密码（需先开两步验证） | **二期再做**（用户已确认暂缓） |
| Outlook | 应用密码 / OAuth2 | 二期 |

- 凭据只存在服务端：AES-256-GCM 加密，DEK 由主密钥 KEK 包裹；KEK 来自环境变量/云 KMS，不进仓库。
- 手机与电脑的设置页都读写同一份服务端配置（`GET/PUT /api/mail/accounts`），均需登录令牌。
- 删除账号即删除 DEK 与派生数据。

## 3. AI 提取

- 端点：OpenAI 兼容（DeepSeek `api.deepseek.com/v1`、MiMo、或任意兼容网关）。
- 请求：`{model, messages, temperature:0.1, max_tokens:500, response_format:{type:"json_object"}}`，超时 8s。
- Prompt：在 MailAssist 基础上扩展为

```json
{"category":"verification|notification|promotion|spam|other",
 "important":true,"summary":"一句话摘要","code":"验证码或null",
 "action":"需要用户做的事或null"}
```

- 成本控制：规则未命中才调 AI；按正文 hash 缓存 24h；每账号每日配额（默认 200 次）；失败降级为规则结果。
- 隐私：可在设置里选「仅规则，不调用 AI」；AI 请求只发正文截断（默认 4000 字）。

## 4. 通知同步（手机 ⇄ 电脑）

- 手机端 `NotificationListenerService` 捕获全部通知；首次见到某 App 时**默认放行并记录**，用户可在设置里按 App 关闭（第二次起不再同步），形成「先全量、后收敛」的白名单。
- **通知只弹窗**：手机通知在电脑上以 Windows Toast 呈现，**不写入电脑剪贴板**；电脑通知同理只推送到手机状态栏。验证码走独立的 `otp.code` 通道，不与通知混用。
- 同步字段：App、标题、正文、时间、类别；**不同步图片**（用户已确认）。
- Android 15 起含验证码的通知默认隐藏内容 → 需要 `adb shell appops set <pkg> RECEIVE_SENSITIVE_NOTIFICATIONS allow`，App 内置引导页检测并一键打开教程。
- 电脑通知 → 手机：桌面端把 Windows 通知（邮件、下载完成等）经同一通道推给手机，避免两套逻辑。
- 离线：摘要存 postgres 7 天，上线后按 `since` 补发。

## 5. 数据流与时序

```
邮件到达 → IDLE 触发 → 拉取 UID → 解析 → 规则命中?
   ├─ 是 → EmailEvent
   └─ 否 → （AI 开启）调用 LLM → EmailEvent
EmailEvent → 写库（摘要）→ WSS 推 notify.push{...} → 手机通知/电脑托盘
                                          └→ 验证码可自动写剪贴板（ttl 60s 后清空）
```

## 6. 安全与合规

- 邮件正文与完整凭据**不落手机**；手机只收摘要 + 验证码。
- 服务端日志不记录正文；错误信息脱敏。
- 用户可导出/删除全部数据（`DELETE /api/mail/accounts`）。
- 上海 ECS + 已备案域名 `df-yugan.online`，邮件数据属个人信息，按最小化原则只存摘要。
