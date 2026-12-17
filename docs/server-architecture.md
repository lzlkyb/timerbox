# 服务器架构与资源规划

> ⚠️ **本文档已迁移**：服务器架构与规范的权威版本在 `D:/AItool/服务器/`（README + architecture/ + standards/ + templates/）。
> 这里保留的是与 TimerBox 项目强相关的测量细节；通用规范以服务器文件夹为准。


> 目标：一台机器上跑 TimerBox 云端 + 后续其它后台服务
> 服务器：Ubuntu 26.04 LTS / 2 核 AMD EPYC / 1.9G 内存 / 41G 可用磁盘

## 一、结论

**装 Docker，但 Caddy 放宿主机。**

上一轮我建议「不用 Docker」，那是因为当时只有 TimerBox 一个服务。**前提变了：要跑多个服务，Docker 的隔离和 `--memory` 防 OOM 价值超过它 135M 的代价。**

但必须做 6 项配置，否则在这台机器上 Docker 会出问题（见第七节）。

---

## 二、服务器现状（实测，2026-12-13 22:00）

```
内存 total 1962M / used 452M / available 1509M / swap 2047M（0 使用）
磁盘 / 49G，已用 5.7G，可用 41G
CPU 2 核 AMD EPYC 7K62
系统 Ubuntu 26.04 LTS (resolute)
已装服务：无（docker/podman/nginx/caddy/pg/redis/node 全都没有）
监听端口：只有 22（SSH）
```

那 452M 里，**腾讯云监控占了约 116M**（YDService 72.7 + barad_agent 25.5 + YDLive 17.2）。这是云厂商装的，动它有风险，按已用算。

---

## 三、内存预算（这张表是核心答案）

装完基础环境后：

| 项 | 占用 | 累计可用余量 |
|---|---|---|
| 系统 + 云监控（现状） | 452 MB | 1509 MB |
| Docker 引擎（dockerd 92 + containerd 43） | −135 MB | **1374 MB** |
| Caddy（宿主机 apt 装） | −25 MB | **1349 MB** |
| TimerBox 云端（9M 应用 + 6M 容器开销） | −15 MB | **1334 MB** |
| Postgres（若以后加，shared_buffers 调 128M） | −100 MB | **1234 MB** |

**结论：装完 Docker + Caddy + TimerBox，还剩约 1350M 给后续服务；再加一个 Postgres 还剩约 1230M。**

按每个 Python/Node 后端 50~150M 算，内存上还能加 **8~15 个**。

### 但真正的瓶颈是 CPU，不是内存

**2 核。** 这是硬约束。

- 内存还剩 1.2G 时，CPU 早就打满了
- Python/Node 后端在构建、冷启动、GC 时会吃满单核
- 一个服务跑满一核，另一个服务立刻变慢
- Docker 的 `--cpus` 能限流，但限流只是把争抢变成排队

**这台机器的实际上限是 4~6 个常驻轻服务**（含 Caddy、数据库、TimerBox）。不是十几个。

如果后续服务里有重 CPU 的（视频转码、模型推理、爬虫并发），这台机器不够，要另开一台。

---

## 四、推荐架构

```
外网 80/443
    │
    ▼
┌─────────────────────────────────────────┐
│ Caddy（宿主机 systemd，apt 装）           │
│ - 自动 ACME 证书                          │
│ - 按域名/路径分流                          │
└──────────────┬──────────────────────────┘
               │ 127.0.0.1:3000 / 3001 / 3002 ...
               │ （只绑回环，不对外）
    ┌──────────┼──────────┬──────────────┐
    ▼          ▼          ▼              ▼
┌────────┐┌────────┐┌────────┐    ┌──────────┐
│TimerBox││服务 B   ││服务 C   │    │Postgres  │
│容器     ││容器     ││容器     │    │容器      │
│:3000   ││:3001   ││:3002   │    │:5432     │
└────────┘└────────┘└────────┘    └──────────┘
    └──────────────────────────────────┘
             docker network（内网）
```

### 三个设计决定

**1. Caddy 用宿主机装，不用容器**

- 它是所有服务的入口，独立于业务；业务容器全挂它也不该挂
- 省一个容器开销（约 6M）
- 证书文件在宿主机 `/var/lib/caddy/`，不散落在各容器卷里
- 加服务 = 改 Caddyfile 加一行 `reverse_proxy`，不用动 compose

Caddy 用 cloudsmith 源（实测 200 可达）：
```sh
sudo apt install -y debian-keyring debian-archive-keyring apt-transport-https curl
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' | sudo gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' | sudo tee /etc/apt/sources.list.d/caddy-stable.list
sudo apt update && sudo apt install caddy
```

**2. 所有业务端口只绑 127.0.0.1**

```yaml
ports:
  - "127.0.0.1:3000:3000"    # 不是 "3000:3000"
```

否则 Docker 直接改 iptables 绕过 ufw，端口会从公网可访问。这是最常见的 Docker 安全事故。

**3. 一个 Postgres 服务所有业务，不要每个业务一个 SQLite**

TimerBox 现在用 SQLite（单租户一个库文件，够用）。但如果后续服务之间要共享数据、要做事务、要并发写，就要上 Postgres。

Postgres 在这台机器上的关键调优（默认 `shared_buffers` 128M 太重）：

```
shared_buffers = 128MB
effective_cache_size = 512MB
work_mem = 4MB
maintenance_work_mem = 32MB
max_connections = 30
```

---

## 五、Docker 在这台机器上的优缺点

### 优点（为什么值得付 135M）

| 优点 | 具体价值 |
|---|---|
| **环境隔离** | 多个后台可能是 Python 3.11 / 3.13、Node 20 / 22 混杂，宿主机装会互相污染。这是多服务场景下 Docker 最大的价值 |
| **`--memory` 硬限制** | 一个服务内存泄漏不会拖垮整机。1.9G 的机器上，这是防 OOM 最省事的手段 |
| **Compose 编排** | 多服务依赖、网络、卷一个文件描述清楚，不用手写 N 个 systemd unit |
| **升级/回滚干净** | 换镜像 tag 就回滚，不用管宿主机残留的文件 |
| **删除彻底** | `docker rm -f` 之后什么都不剩，不会留下装了一半的 Python 环境 |
| **日志统一** | 容器 stdout 进 journald（持久化），`journalctl CONTAINER_NAME=...` 或 `docker logs` 都能查，发版重建容器不丢 |

### 缺点（都是这台机器上的真问题）

| 缺点 | 具体代价 |
|---|---|
| **常驻 135M** | 占可用内存 9%。这是纯开销，不产出任何业务价值 |
| **每容器再加 4.3~7.4M** | shim + docker-proxy。`userland-proxy: false` 可降到 4.3M |
| **`get.docker.com` 不通** | 官方一键脚本用不了（实测 000）。必须走 apt 源 |
| **Docker Hub 完全不通** | 实测 `registry-1.docker.io` 超时。不配加速器什么都拉不下来 |
| **日志默认无上限** | `json-file` 不配 `max-size` 会写满 41G 磁盘。这是小盘 VPS 最常见的炸法 |
| **磁盘占用大** | Docker 包 379M + overlay2 镜像层 2~5G。41G 放得下，但要盯 |
| **`docker.sock` 是高危面** | 加进 `docker` 组 ≈ 拿到 root。不要让不可信的人进这个组 |
| **dockerd 是单点** | 它崩了所有容器一起挂。systemd 原生下各服务互不影响 |
| **构建慢** | 2 核构建多阶段镜像会很久。所以**镜像必须在 CI 构建，服务器只 pull** |

### 和替代方案比

| | Docker | Podman 5.7 | systemd 原生 |
|---|---|---|---|
| 引擎常驻 | 135 MB | **0** | **0** |
| 每容器开销 | 4.3~7.4 MB | conmon 2.5 + pasta 17 ≈ **19.5 MB** | 0 |
| 3 个服务总数 | 135 + 22 = **157 MB** | 0 + 58 = **58 MB** | **0** |
| 环境隔离 | ✓ | ✓ | ✗（污染宿主机） |
| 防 OOM | `--memory` 简单 | 同样支持，配置更绕 | `MemoryMax=` 要手写 |
| 学习成本 | 低 | 中（Quadlet） | 高（手写多 unit） |
| 适配度 | **推荐** | 省 100M 但更折腾 | 单服务最优，多服务差 |

**为什么不选 Podman**：它每容器 19.5M 的 conmon+pasta 反而比 Docker 贵，无常驻引擎省下的 135M 被 3 个容器吃掉一半。省 100M 换 Quadlet 学习成本和迁移风险，不划算。

**为什么不选 systemd 原生**：只在「服务都是 Rust/Go 单二进制」时才成立。一旦有 Python/Node 后台，宿主机环境会被反复污染，后面很难收拾。

---

## 六、软件源实测（这台机器的网络很特殊）

| 源 | 结果 | 用途 |
|---|---|---|
| `github.com` | **000 超时** | 不能用 release 下载、不能 git clone |
| `get.docker.com` | **000** | 官方一键脚本用不了 |
| `download.docker.com` | 200，有 `resolute` 包（29.9.3） | **Docker 走这个** |
| `mirrors.tencent.com/docker-ce` | **200，0.10s** | **更快，优先** |
| `registry-1.docker.io` | **000 超时** | 必须配镜像加速器 |
| `mirror.ccs.tencentyun.com` | **200，22ms，免鉴权** | **镜像加速器用这个** |
| `dl.cloudsmith.io`（Caddy） | 200 | Caddy 源 |
| `apt.postgresql.org` | 200，2.2s | Postgres 新版本 |
| `deb.nodesource.com` | 200 | Node 源 |
| `packages.redis.io` | 403 | 用 Ubuntu 自带 redis 即可 |

**两条硬约束：不能用 GitHub，不能用 Docker Hub。** 所有方案都必须绕开这两条。

---

## 七、装 Docker 必须做的 6 项配置

一项不做，后面都会出问题。

### 1. 用腾讯云内网 apt 源装（不用 get.docker.com）

```sh
sudo install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://download.docker.com/linux/ubuntu/gpg | sudo gpg --dearmor -o /etc/apt/keyrings/docker.gpg
echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/docker.gpg] https://mirrors.tencent.com/docker-ce/linux/ubuntu resolute stable" | sudo tee /etc/apt/sources.list.d/docker.list
sudo apt update && sudo apt install -y docker-ce docker-ce-cli containerd.io docker-compose-plugin
```

### 2. 配镜像加速器（不配什么都拉不下来）

`/etc/docker/daemon.json`：
```json
{
  "registry-mirrors": ["https://mirror.ccs.tencentyun.com", "https://docker.m.daocloud.io"],
  "userland-proxy": false,
  "log-driver": "json-file",
  "log-opts": { "max-size": "10m", "max-file": "2" }
}
```

`userland-proxy: false` 省 3MB/容器，`log-opts` 防止日志写满磁盘。

以上 `json-file` 只是 daemon 默认。timerbox 的 app 容器在 `cloud/docker-compose.yml` 里显式改用 `journald` 驱动：日志落到宿主机 `/var/log/journal`（已持久化，`Storage` 默认 persistent），容器 `--force-recreate` 换版本后旧日志仍保留，可用 `journalctl CONTAINER_NAME=timerbox-app-1` 或 `journalctl -t timerbox-app` 查。`json-file` 的日志文件挂在容器自己的目录下，重建容器即删除，这是之前发版后查不到历史日志的原因。

验证：`docker pull hello-world` 必须成功。

### 3. 每个容器显式限内存

**单机 compose 的 `deploy.resources.limits` 会被忽略**，必须用 `mem_limit`：

```yaml
services:
  app:
    mem_limit: 256m
    memswap_limit: 512m
    cpus: 1.0
```

### 4. 加 zram（2G 内存最关键的一项）

实测（2G VPS 跑 5 个容器）：纯磁盘 swap 和纯 zram 都会 OOM，**zram + swap 是唯一 0 次 OOM 的组合**。

```sh
sudo apt install -y zram-tools
echo "ALGO=zstd
PERCENT=50" | sudo tee /etc/default/zramswap
sudo systemctl restart zramswap
```

### 5. 端口全部绑 127.0.0.1

见第四节第 2 点。

### 6. 定期清理

```sh
docker system prune -af --volumes   # 谨慎：会删未使用的卷
```

加个 weekly timer 更好，但要排除有数据的卷。

---

## 八、扩展路线

按顺序做，每步都能验证：

| 阶段 | 做什么 | 内存后余量 |
|---|---|---|
| 0 | 现在（只有系统） | 1509 MB |
| 1 | 装 Docker + Caddy + TimerBox | 约 1334 MB |
| 2 | 加第一个后续服务（容器） | 约 1250 MB |
| 3 | 加 Postgres（多业务共享数据） | 约 1150 MB |
| 4 | 加 2~3 个服务 | 约 850 MB |
| 5 | **CPU 开始成为瓶颈，停止加服务** | — |

第 5 步不是内存不够，是 2 核不够。判断信号：`top` 里 load average 长期 > 2。

---

## 九、端口：80 不是必需的，443 是

先说结论：**80 可以关，443 不能关。**

### 为什么 80 能省掉

Let's Encrypt 三种验证方式（官方文档 2026-02-12 更新仍在列）：

| 挑战 | 端口 | 只开 443 行不行 | 限制 |
|---|---|---|---|
| HTTP-01 | **固定 80，不可改** | ✗ | ACME 规范硬编码，重定向也只接受 80/443 |
| **TLS-ALPN-01** | **固定 443** | **✓** | 不支持通配符；多台服务器要返回同样内容 |
| DNS-01 | 无端口要求 | ✓ | 需 DNS API 凭据；不支持 IP 证书 |

TLS-ALPN-01 已标准化为 RFC 8737，官方优势里就写着 "It works if port 80 is unavailable to you"。

Caddy 默认两种挑战**都开**，80 不通会自动回落到 TLS-ALPN-01。所以即使你不放通 80，证书通常也能签下来——但日志里会有 80 端口的报错噪音，而且它会占着 80 起一个跳转服务。要干净地只走 443，得显式关掉 HTTP-01。

### Caddy 配置：只走 443

```
{
    auto_https disable_redirects
}

timerbox.ccbridges.xyz {
    tls {
        issuer acme {
            ca https://acme-v02.api.letsencrypt.org/directory
            email you@example.com
            disable_http_challenge
        }
    }
    reverse_proxy 127.0.0.1:3000
}
```

两点注意：
- `auto_https disable_redirects`（只关跳转、保留证书自动化），**不是** `auto_https off`（那个会把证书自动化一起关掉）
- 也可以用 CLI 全局关：`caddy run -disable-http-challenge`

### 只开 443 的实际代价

**用户必须手动输 `https://`。** 在浏览器地址栏打 `timerbox.ccbridges.xyz` 默认走 80，80 不通就是连接失败——不是跳转，是打不开。这对面向普通用户的产品体验很糟。

对 API、桌面端、移动端无所谓：它们走的是配置里的完整 URL，客户端自己会写 `https://`。

**所以判断标准是：这个入口有没有人用浏览器手输地址？**
- TimerBox 云端有登录页 → **建议开 80**，只用来做一次 301 跳转，成本是零（Caddy 自带）
- 纯 API / webhook 入口 → 可以只开 443

### 只开 443 的其它坑

1. **多节点会失败**：TLS-ALPN-01 要求域名所有 A/AAAA 记录指向的机器返回同样验证内容。以后加机器做负载均衡时随机打到没有证书状态的节点，验证就过不去。那种场景要用 DNS-01。
2. **IPv6 也要通**：CA 会先查 AAAA，如果 AAAA 指向一台 443 不通的机器，验证直接失败。要么补 AAAA，要么确认 IPv6 侧 443 也放通。
3. **通配符只能用 DNS-01**：以后要 `*.ccbridges.xyz` 就必须配 DNS API 凭据（Caddy 支持 `tencentcloud` provider），跟 80 无关。
4. **续期也走 443**：90 天到期前约 1/3 就开始续，那会儿 443 也得在。

### 一个更省事的替代：Cloudflare 代理

如果域名 NS 托管在 Cloudflare（免费版够用），可以让 CF 终结 TLS、回源到服务器的 8443 或任意端口：

- **不需要 443 放通**，也不需要 80
- **不需要备案**（流量入口是 CF 的境外节点，不是你的大陆机器）
- 证书由 CF 管，服务器上用自签或 CF Origin Certificate 即可

代价：CF 免费版在国内访问速度一般，且流量过第三方。如果这是内部工具或用户量不大，这条路比折腾备案 + 安全组快得多。

---

## 十、还没解决的前置

| # | 事项 | 阻塞什么 | 有没有绕法 |
|---|---|---|---|
| 1 | 安全组放通 443 | 外网完全不通 | 无，必须做 |
| 2 | 安全组放通 80 | 浏览器输域名打不开 | **有：只开 443，用户手输 https://；或用 CF** |
| 3 | ICP 备案 | 大陆机器 80/443 会被拦 | **有：走 Cloudflare 代理，入口在境外** |
| 4 | 域名定哪个 | `ccbridges.xyz` 归 cc-bridge | 无，必须你定 |

第 2、3 项都有替代路径，但都有代价。第 1、4 项绕不过去。

---

## 十一、一句话总结

**内存不是问题，CPU 是。** 1.9G 装完 Docker 还能剩 1350M，够跑 4~6 个常驻轻服务；但 2 核会很早开始争抢，加服务前先看 load average，别看 free。

**80 可以不要，443 不能不要。** 只开 443 用 TLS-ALPN-01 能签证书，代价是用户得手输 `https://`。不想折腾备案就走 Cloudflare 代理。
