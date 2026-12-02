# 部署方案（阿里云上海 8.159.140.16 + df-yugan.online）

已实测的服务器现状（2026-12-02，通过 `dev@8.159.140.16` 只读检查）：

| 项 | 实测值 |
|----|--------|
| CPU / 内存 | 2 vCPU / 约 1.7 GB 可用 |
| 磁盘 | 40 GB，已用 15% |
| 已装 | nginx（80/443 已监听）、certbot、fail2ban、git |
| 未装 | Docker（本项目不装，走 systemd） |
| 端口 | 80/443 nginx；8091/8092/8093 为现有 Node 服务（仅 127.0.0.1） |
| 域名 | `df-yugan.online` 已备案、已签发证书 |

带宽：**100 Mbps**（2026-12-02 确认；旧笔记误记 3M 已更正）。

**流量策略（硬约束）**：服务器流量有限，**文件/图片字节不经过服务器**。服务器只承担控制面（信令、在线状态、离线队列、设置、邮件轮询），文本剪贴板单条约 1 KB，可接受。

## 1. 子域规划（均未被占用）

| 子域 | 记录 | 用途 |
|------|------|------|
| `relay.df-yugan.online` | A → 8.159.140.16 | WSS 长连接中继 |
| `api.df-yugan.online` | A → 8.159.140.16 | 设备/配对/设置（可与 relay 同进程） |
| `blob.df-yugan.online` | CNAME → OSS Bucket | 大文件预签名直传 |
| `status.df-yugan.online` | A → 8.159.140.16 | 监控页（uptime-kuma，可后置） |

证书：复用 nginx + certbot（`certbot --nginx -d relay.df-yugan.online`），无需 Caddy；80 端口已开，HTTP-01 可直接签。

## 2. 进程结构（不装 Docker）

```
nginx :443
 ├─ relay.df-yugan.online  → 127.0.0.1:8094  relay.service（Rust axum WSS）
 ├─ api.df-yugan.online    → 127.0.0.1:8094  （同进程）
 └─ df-yugan.online        → 现有静态站/8091/8092/8093（保持不变）

relay.service → SQLite（/var/lib/yuclipboard/data.db）   ← 省内存，暂不用 Postgres
             → 内存态在线表 + 离线队列（≤50 条/设备，7 天）
大文件 → 阿里云 OSS 预签名（blob.df-yugan.online）；服务器**不中转**文件字节
图片/文件优先局域网直传，公网只传 OSS 预签名 URL（几 KB）
```

内存预算（1.7 GB 机器，现有服务约 700 MB 占用）：

| 进程 | 预算 |
|------|------|
| relay（Rust） | 20–40 MB |
| mail-worker（Rust，可并入 relay） | 20–40 MB |
| SQLite | 页缓存 32 MB |
| 余量 | ≥ 800 MB 留给现有 nginx/Node |

> 若后续需要 Postgres，再评估升配到 4G；MVP 不引入。

## 3. systemd 单元

```ini
# /etc/systemd/system/yuclipboard-relay.service
[Unit]
Description=YuClipboard relay (WSS)
After=network-online.target
[Service]
User=yuclipboard
ExecStart=/opt/yuclipboard/bin/yuclipboard-relay --addr 127.0.0.1:8094 --db /var/lib/yuclipboard/data.db
Restart=always
RestartSec=3
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
ReadWritePaths=/var/lib/yuclipboard
[Install]
WantedBy=multi-user.target
```

mail-worker 同法，`--addr 127.0.0.1:8095`，凭据 KEK 放 `/etc/yuclipboard/env`（`0600`）。

## 4. nginx 配置片段

```nginx
server {
    listen 443 ssl http2;
    server_name relay.df-yugan.online;
    # certbot 自动补 ssl_certificate 两行
    location /ws {
        proxy_pass http://127.0.0.1:8094;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
    }
    location /api/ { proxy_pass http://127.0.0.1:8094; }
}
```

要点：WSS 必须 `Upgrade/Connection`；`proxy_read_timeout 3600s` 避免空闲断；关 `proxy_buffering` 大帧。

## 5. 发布流程

1. 本地 `cargo build --release`（x86_64-unknown-linux-gnu，交叉或用 GitHub Actions）。
2. `scp` 二进制到 `/opt/yuclipboard/bin/`，`systemctl restart yuclipboard-relay`。
3. `certbot --nginx -d relay.df-yugan.online -d api.df-yugan.online` 首次签证书。
4. 校验：`curl -sI https://relay.df-yugan.online/ws`（在服务器上用 python 测，本地 schannel 会返回 000）。

## 6. 安全

- 安全组仅放行 22（限 IP）/80/443；ufw 当前 inactive，靠安全组即可，后续可启用。
- relay 端到端零知识：消息体加密，服务端只留长度、设备 ID、时间戳。
- SSH 继续用 `dev` + key（`E:\Aliyun\aliyun_sh`），非交互 `sudo -n`。
- 备份：`/var/lib/yuclipboard/data.db` 每日 `sqlite3 .backup` 到 `/var/backups/yuclipboard/`，保留 7 天。
- 日志：journald + `journalctl -u yuclipboard-relay -f`。

## 7. 待确认

- ~~带宽待确认~~ → 已确认为 100 Mbps；服务器不中转文件字节，只做控制面。
- 是否允许在服务器安装 Rust 构建产物（仅二进制，不放源码）——计划只传二进制。
- 是否复用现有 8091–8093 之外的端口 8094/8095。
