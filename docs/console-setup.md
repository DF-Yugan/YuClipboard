# 阿里云控制台配置清单（一次性，约 20 分钟）

> 目标：让 `relay / api / status / blob` 四个子域可访问，服务器 443 可用于 WSS，OSS 可直传。
> 控制台操作由你在网页完成；服务器内部的 nginx 配置、证书签发、systemd 服务由我用 SSH 完成。
> 主域 `df-yugan.online` 已备案，子域**无需重新备案**（备案按主域主体走）。

---

## 第 0 步：先确认两件事（1 分钟）

| 检查 | 在哪看 | 期望 |
|------|--------|------|
| 域名解析是否在阿里云 | 控制台 → 云解析 DNS → 域名列表 | 能看到 `df-yugan.online` |
| ECS 公网 IP | 控制台 → 云服务器 ECS → 实例 | `8.159.140.16`，地域华东2（上海） |

如果域名 DNS 不在阿里云（在别家），第 2 步的解析记录要去那家服务商加，其余步骤不变。

---

## 第 1 步：安全组放行端口（3 分钟）

路径：**云服务器 ECS → 实例 → 点实例名 → 安全组 → 配置规则 → 入方向 → 手动添加**

| 端口 | 协议 | 授权对象 | 说明 |
|------|------|----------|------|
| 22 | TCP | **你的家庭/公司公网 IP**/32 | SSH，别对 0.0.0.0/0 开放 |
| 80 | TCP | 0.0.0.0/0 | 证书签发（HTTP-01）+ HTTP 跳转 |
| 443 | TCP | 0.0.0.0/0 | HTTPS / WSS |
| 8094 | — | **不要加** | relay 只监听 127.0.0.1，由 nginx 反代 |
| 8091-8093 | — | **不要加** | 现有服务本来就是本机回环 |

出方向保持默认「全部放行」即可。

> 查自己公网 IP：浏览器搜「我的IP」。如果家里是动态 IP，后续可在安全组里改成公司 IP 或临时放开（用完再收）。

---

## 第 2 步：添加 4 条 DNS 记录（5 分钟）

路径：**云解析 DNS → df-yugan.online → 解析设置 → 添加记录**

| 主机记录 | 记录类型 | 记录值 | TTL | 用途 |
|----------|----------|--------|-----|------|
| `relay` | A | `8.159.140.16` | 600 | WSS 长连接中继 |
| `api` | A | `8.159.140.16` | 600 | REST（与 relay 同进程） |
| `status` | A | `8.159.140.16` | 600 | 监控页（可后置） |
| `blob` | CNAME | `yuclipboard-blob.oss-cn-shanghai.aliyuncs.com` | 600 | OSS 自定义域名（第 3 步建好桶后确认桶名再填） |

注意：
- **不要**给 `relay`/`api` 加 AAAA（IPv6）记录，除非你确认 ECS 有 IPv6——本机没有，加了会解析超时。
- 解析生效一般 1–10 分钟；可 `ping relay.df-yugan.online` 看是否指向 8.159.140.16。

---

## 第 3 步：创建 OSS Bucket（5 分钟，文件功能才需要）

> 文本/图片剪贴板 + 通知不需要 OSS，可以等 M3 再做。但桶名要先定，因为第 2 步的 CNAME 要用。

路径：**对象存储 OSS → Bucket 列表 → 创建 Bucket**

| 字段 | 填写 |
|------|------|
| Bucket 名称 | `yuclipboard-blob`（全局唯一；若被占用改成 `yuclipboard-blob-<你的缩写>`，DNS 同步改） |
| 地域 | 华东2（上海）— 与 ECS 同地域，内网互通、延迟低 |
| 存储冗余 | 本地冗余 LRS（便宜） |
| 读写权限 | **私有**（绝不要「公共读」） |
| 版本控制 | 关闭 |
| 服务端加密 | 可选「OSS 完全托管」 |
| 日志/跨域 | 都先不开（原生客户端不需要 CORS） |

### 3.1 绑定自定义域名

**Bucket → 数据管理 → 域名管理 → 绑定域名**：填 `blob.df-yugan.online`。

### 3.2 HTTPS 证书（自定义域名必须）

1. **数字证书管理服务 → 免费证书 → 申请证书**，域名填 `blob.df-yugan.online`，选「DNS 验证」（会自动加 TXT 记录）。
2. 签发后「下载 → Nginx 格式」，得到 `.pem` + `.key`。
3. 回到 **OSS → 域名管理 → blob.df-yugan.online → 证书托管 → 上传**，粘贴 pem/key。
4. 也可直接在阿里云证书控制台「部署到 OSS」。

> 免费证书一年 20 张，够用；到期前 30 天控制台会提醒。

### 3.3 给 relay 发预签名 URL 的凭据

路径：**RAM 访问控制 → 用户 → 创建用户**（勾「使用永久 AccessKey」，名称 `yuclipboard-relay`）。

自定义权限策略（只允许这个桶的读写，别给 OSSFullAccess）：

```json
{
  "Version": "1",
  "Statement": [
    {
      "Effect": "Allow",
      "Action": ["oss:PutObject", "oss:GetObject", "oss:DeleteObject", "oss:AbortMultipartUpload", "oss:ListParts"],
      "Resource": ["acs:oss:*:*:yuclipboard-blob/*"]
    }
  ]
}
```

创建后把 **AccessKey ID / Secret** 发我（或你自己写进服务器 `/etc/yuclipboard/env`，格式 `OSS_AK=...`、`OSS_SK=...`），**不要提交到 Git**。

> 更安全的进阶做法：给 ECS 绑定 RAM 角色，用 STS 临时凭据，磁盘上不落 AK。MVP 用 AK + 文件权限 0600 即可，后续可换。

---

## 第 4 步：ECS 实例侧设置（3 分钟）

路径：**ECS → 实例 → 更多 → 实例设置**

| 项 | 建议 |
|----|------|
| 自动快照策略 | 开启，每天 03:00，保留 7 天（防手滑） |
| 云监控 | 开启「带宽」「公网流出流量」告警，阈值 80% |
| 实例名称 | 可改为 `yuclipboard-relay` 便于识别 |

> 不用重装系统、不用换镜像；Ubuntu 26.04 现有环境够用。

---

## 第 5 步：这些不用你在控制台点（我来做）

以下我通过 SSH 完成，你不需要操作：

1. 建系统用户 `yuclipboard`、目录 `/opt/yuclipboard`、`/var/lib/yuclipboard`。
2. nginx 新增 3 个 server 块（relay/api/status），`proxy_read_timeout 3600s` 支持 WSS 长连接。
3. `certbot --nginx -d relay.df-yugan.online -d api.df-yugan.online -d status.df-yugan.online` 签证书（依赖第 1 步 80 端口 + 第 2 步解析）。
4. 上传 `yuclipboard-relay` 二进制，写 systemd unit，`systemctl enable --now`。
5. 用 `curl`（服务器上）和 `wss` 客户端做连通性验证。
6. 每日 SQLite 备份到 `/var/backups/yuclipboard/`。

---

## 验收清单

- [ ] `ping relay.df-yugan.online` → 8.159.140.16
- [ ] 安全组：22 限 IP、80/443 放行
- [ ] OSS 桶 `yuclipboard-blob` 私有 + 自定义域名 + HTTPS
- [ ] RAM 用户只有该桶读写权限
- [ ] 快照策略 + 流量告警已开

完成第 1、2 步就可以让我开始部署 relay 骨架；第 3 步可以等文件功能开发时再补。

---

## 费用与流量提醒

| 项 | 计费 | 量级 |
|----|------|------|
| ECS | 包年包月 | 已付 |
| 公网流量 | 按流量计费（100 Mbps 是峰值带宽） | 只走文本/信令，月均 MB 级 |
| OSS 存储 | 标准 LRS 约 0.12 元/GB/月 | 图片按 20 MB 估，100 张≈2 GB≈0.24 元/月 |
| OSS 外网下行 | 约 0.5 元/GB | 单次 20 MB 图片≈0.01 元 |
| 证书 | 免费 DV | 0 元 |

**硬约束**：文件/图片字节永远不经过 ECS（ADR-0013），OSS 单独计费、可随时看账单。
