# TimerBox 云端部署方案

> ⚠️ **本文档已迁移**：服务器架构与规范的权威版本在 `D:/AItool/服务器/`（README + architecture/ + standards/ + templates/）。
> 这里保留的是与 TimerBox 项目强相关的测量细节；通用规范以服务器文件夹为准。


> 基于 2026-12-13 对 `43.143.88.91` 的实测数据，不是文档推测。

## 一、先看清现实

### 服务器实测

| 项 | 实测值 | 对部署的意义 |
|---|---|---|
| 系统 | Ubuntu 26.04 LTS x86_64 | ✓ Debian 系，compose 方案直接适配 |
| CPU | 2 核 AMD EPYC 7K62 | 编译很慢，运行够用 |
| 内存 | **1.9G**（可用 1.5G）+ 2G swap | 🔴 **编译的硬约束** |
| 磁盘 | 49G，可用 41G | ✓ 充足 |
| Docker | **未装** | 需安装 |
| 80/443 | **云安全组未放通**（实测外网 000） | 🔴 必须先开 |
| 正在监听 | 只有 22 (sshd) 和 53 (resolved) | ✓ 干净，无冲突 |
| 域名 | `ccbridges.xyz` / `www.ccbridges.xyz` → 43.143.88.91 | ✓ 已解析 |
| 系统 OpenSSL | 不需要（项目全用 rustls） | ✓ 二进制依赖干净 |

### 五条实测判据

**1. 80/443 是被云侧封的，不是防火墙**

在服务器上用 `sudo python3 -m http.server 80` 起了一个服务，`ss -ltn` 显示 `0.0.0.0:80 LISTEN`，同时从外网 `curl` 返回 `000`（超时，不是拒绝）。`ufw` 是 inactive。

结论：**腾讯云控制台的安全组没放通 80/443**。这一步只能你去做。

**2. 这台机器不适合编译**

`Cargo.lock` 里 293 个包，含 `sqlx`、`rustls`、`ring`、`hyper`、`tokio`、`argon2` 这些吃内存的大户。`cargo build --release` 默认按核数开 codegen unit，1.5G 可用内存基本必然 OOM（swap 抖动下即使不 OOM 也要 20 分钟以上）。

**3. 但运行很轻**

本机实测（2026-12-13 复测）：release 二进制 12.7MB，**空闲 RSS 8.6MB**，跑完 120 次请求后 10.0MB。比早前估算的 30~50MB 低一个量级——之前那个数字是经验值，这次是测出来的。

1.9G 跑 TimerBox 云端 + Caddy 绰绰有余。真实开销的大头在容器层（约 150MB），不在应用。详见 `deploy-resources.md`。

**这把部署拆成了两件事：编译放别处，运行放这里。**

**4. 🔴 Docker Hub 完全不可达（这条决定方案细节）**

| 仓库 | 实测结果 |
|---|---|
| `registry-1.docker.io`（Docker Hub） | **000 / 超时 10s，不通** |
| `ghcr.io` | 200，1.7s，**可用** |
| `mirror.ccs.tencentyun.com` | 200，**22ms，免鉴权**（腾讯云内网源） |
| `docker.m.daocloud.io` | 401，37ms（可用） |
| `github.com` 主站 | 000 / 超时，不通 |

后果：`docker compose` 里的 `caddy:2`、Dockerfile 里的 `rust:1.96.0-bookworm` **都拉不下来**，必须先配镜像加速器。`git clone` GitHub 也不行，代码得走 Gitee 或 scp。

**5. GHCR 能拉通，方案 A 成立**

`ghcr.io` 匿名拉 `stefanprodan/podinfo` manifest：拿到 token、200、1.7s。所以「CI 构建镜像推到 GHCR、服务器 pull」这条路是通的 —— 但镜像里的基础层仍要经过加速器。

---

## 二、三套方案

### 方案 A：CI 构建镜像 → 服务器拉取（推荐）

**做法**：GitHub Actions 里加一个 job，构建 `linux/amd64` 镜像推到 GHCR；服务器只 `docker compose pull && up -d`。

**代价**
- CI 增加约 5~7 分钟（首次无缓存的 cargo build）
- 需要 GHCR 公开读，或服务器配一个只读 token
- 需要新增一个 workflow（约 40 行）

**收益**
- 服务器不编译，1.9G 内存完全不是问题
- 同一个镜像可复现，本地与生产一致
- 升级变成 `docker compose pull`，30 秒完成
- 顺带补上现在**完全没被验证过的 docker build**（现在 CI 只跑 fmt/clippy/test）

**风险**：GitHub Actions 构建 linux/amd64 镜像，服务器在国内拉 GHCR 可能慢。可以在服务器上配 registry 镜像，或改用 Gitee 的制品。

---

### 方案 B：服务器本机编译（不推荐）

**做法**：装 Rust 工具链，`git clone` 后 `cargo build --release`。

**代价**
- 装 rustup + 工具链约 1.2G 磁盘、下载 200M+
- 必须限制 `CARGO_BUILD_JOBS=1`，否则 OOM
- 实测同类规模在 2 核 1.9G 机器上约 25~40 分钟
- 每次升级都要重来，且升级期间服务中断

**唯一收益**：不依赖外部构建服务。

**否决理由**：为了省一次 CI 配置，把每次发版变成 30 分钟的高风险操作，不划算。而且 1.9G 编译有真实 OOM 风险，我无法保证成功。

---

### 方案 C：本地交叉编译 → scp 传二进制（折中）

**做法**：在你能跑的 Linux 环境（WSL / Docker Desktop / 另一台机器）编出静态二进制，`scp` 上去，用 systemd 跑，前面挂 Caddy。

**代价**
- 需要你有一台能跑 Linux 构建的机器
- 二进制与配置分离，升级要手动传
- 失去 Docker 的环境隔离

**收益**：不占服务器内存，也不需要 CI 改动。

**适用**：如果你不想让 GitHub 参与生产部署。

---

## 三、推荐方案 A 的完整步骤

### 阶段 0：你要做的三件事（我做不了）

| # | 事项 | 在哪做 | 为什么必须 |
|---|---|---|---|
| 1 | **放通安全组 443** | 腾讯云控制台 → 轻量/CVM → 防火墙 | 实测外网不通，这是物理闸。**443 必须有** |
| 1b | 放通 80（可选） | 同上 | 不放通也能签证书（走 TLS-ALPN-01），但用户浏览器手输域名会打不开。详见 `server-architecture.md` 第九节 |
| 2 | **确认 ICP 备案** | 腾讯云备案控制台 | 大陆服务器开 443 也要备案，否则会被拦。**没备案的话 HTTPS 证书都申请不到**。绕法：走 Cloudflare 代理，入口在境外 |
| 3 | 决定域名给谁 | — | `ccbridges.xyz` 是 cc-bridge 的域名，TimerBox 云端也用它会冲突 |

> 第 3 点必须你定。三个选项：
> - **a)** 用 `timerbox.ccbridges.xyz`（子域名，Caddy 自动签证书，互不影响）← 推荐
> - **b)** 用 `ccbridges.xyz` 根域名，但那 cc-bridge 就没法用了
> - **c)** 新买一个域名

### 阶段 1：CI 加镜像构建（我写，约 40 行）

新增 `.github/workflows/cloud-image.yml`：
- 触发：`v*` tag + 手动 + master 上的 `cloud/**` 变更
- 构建 `linux/amd64`，推 `ghcr.io/lzlkyb/timerbox-cloud`
- 打两个 tag：`latest` 和 commit sha
- 用 `docker/build-push-action` + GHA 缓存

同时给 `build.yml` 的 cloud job 加一步 **`docker build` 但不推送**，把「Dockerfile 能不能构建」变成每次 PR 都验的事。

### 阶段 2：服务器初始化（我给脚本，你确认后我执行）

```sh
# 1. 配 Docker 镜像加速器（不配的话 docker 什么都拉不下来）
sudo mkdir -p /etc/docker
sudo tee /etc/docker/daemon.json >/dev/null <<'EOF'
{
  "registry-mirrors": [
    "https://mirror.ccs.tencentyun.com",
    "https://docker.m.daocloud.io"
  ]
}
EOF

# 2. 装 Docker
# 🔴 get.docker.com 在本机实测 000 不通，不能用官方一键脚本
# 改走 apt 源（腾讯云内网镜像，实测 0.10s；官方 download.docker.com 也可达）
sudo install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://download.docker.com/linux/ubuntu/gpg | sudo gpg --dearmor -o /etc/apt/keyrings/docker.gpg
echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/docker.gpg] https://mirrors.tencent.com/docker-ce/linux/ubuntu resolute stable" | sudo tee /etc/apt/sources.list.d/docker.list
sudo apt update && sudo apt install -y docker-ce docker-ce-cli containerd.io docker-compose-plugin
sudo systemctl restart docker
sudo usermod -aG docker ubuntu

# 3. 验证加速器真的生效
docker info | grep -A3 "Registry Mirrors"
docker pull hello-world        # 这一步必须成功，否则后面全白搭

# 4. 建目录
sudo mkdir -p /opt/timerbox/{data,secrets,backups}
sudo chown -R 10001:10001 /opt/timerbox/data

# 5. 主密钥（只在服务器生成，绝不出这台机器）
sudo openssl rand -out /opt/timerbox/secrets/master.key 32
sudo chmod 400 /opt/timerbox/secrets/master.key
sudo chown 10001:10001 /opt/timerbox/secrets/master.key
```

> `git clone` 走不通 GitHub（实测 000）。用 `scp` 把仓库里的 `cloud/docker-compose.yml`、`cloud/Caddyfile`、`cloud/backup.sh` 三个文件传上去就够了 —— 镜像构建在 CI 做，服务器不需要源码。

### 阶段 2b：把 compose 改成拉镜像

服务器上只需要这三个文件，`docker-compose.yml` 改成：

```yaml
services:
  app:
    image: ghcr.io/lzlkyb/timerbox-cloud:latest   # 原来是 build: .
    # build: . 删掉
    restart: unless-stopped
    environment:
      # ... 其余与仓库里一致
```

这样服务器**完全不编译**，1.9G 内存只用来跑服务。

### 阶段 3：配置与启动

**`/opt/timerbox/.env`**（我生成，你填 3 个值）
```sh
TIMERBOX_DOMAIN=timerbox.ccbridges.xyz
TIMERBOX_ADMIN_EMAIL=你的邮箱
TIMERBOX_ADMIN_PASSWORD=至少12位
TIMERBOX_REGISTRATION=invite
TIMERBOX_METRICS_TOKEN=<openssl rand -hex 24 生成>
```

`TIMERBOX_DOMAIN` 决定 Caddy 给哪个域名签证书。**它必须已经解析到这台机器，且 80 端口能从公网访问** —— Let's Encrypt 的 HTTP-01 挑战靠这个。

### 阶段 4：验收（每一层都要过）

| 层 | 命令 | 期望 |
|---|---|---|
| 镜像拉取 | `docker compose pull` | 不走 Docker Hub，全部走加速器 |
| 容器 | `docker compose ps` | app 与 caddy 都 `healthy` |
| 应用 | `docker compose exec app curl -fsS localhost:3000/healthz` | `ok` |
| HTTPS | `curl -I https://域名` | `200` + HSTS 头 |
| 证书 | `curl -vI https://域名 2>&1 \| grep expire` | 有效期 90 天 |
| 指标鉴权 | `curl -o /dev/null -w '%{http_code}' https://域名/metrics` | **401**（已配 token 但未带）；未配 token 时为 **404**（端点不存在） |
| 指标可用 | 带 Bearer 头访问 | `200` |
| 登录 | 浏览器打开 | 能进看板 |
| 端口隔离 | 从外网访问 `IP:3000` | **不通**（只在容器内网） |
| 重启幂等 | `docker compose restart app` | 未重复创建管理员，旧密码仍可登录 |

### 阶段 5：桌面端接线

在 GitHub 仓库设置 `TIMERBOX_CLOUD_ORIGIN=https://timerbox.ccbridges.xyz`（**现在没设，发版会被 preflight 拦**），之后打的包默认就指向你部署的服务器。

---

## 四、我的判断

**技术上能部署，但今天不能。**

三个硬前置没满足，都不是技术问题，是你要去控制台/备案系统解决的：

1. **安全组 80/443 未放通** —— 实测服务器本地起了 80 服务、外网仍是 `000`。这是物理闸。
2. **备案状态未知** —— 大陆（腾讯云）机器，未备案的域名开 80/443 会被拦，Let's Encrypt 的 HTTP-01 挑战也完不成，证书签不下来。
3. **域名归属未定** —— `ccbridges.xyz` 现在归 cc-bridge。TimerBox 云端用它俩会打架。

**技术上我要做的**：
- CI 镜像构建 workflow（`linux/amd64` 推 GHCR），顺带补上 docker build 从来没被验证的盲区
- 服务器初始化脚本（含镜像加速器，这条不配什么都拉不下来）
- 部署验收清单

---

## 五、需要你先回答的三个问题

| # | 问题 | 为什么现在就要定 |
|---|---|---|
| 1 | **域名用哪个？** `timerbox.ccbridges.xyz` / `ccbridges.xyz` / 新域名 | 决定 `.env` 的 `TIMERBOX_DOMAIN`、桌面端的 `TIMERBOX_CLOUD_ORIGIN`、以及 cc-bridge 会不会被撞 |
| 2 | **备案完成了吗？** 这个域名有没有 ICP 号 | 没有的话 80/443 打不开，证书也签不下来。这不是我能绕的 |
| 3 | **管理员邮箱与初始密码** | 只在首次启动用，密码 ≥12 位 |

答完这三个，我就把 CI workflow 和服务器脚本写完，然后按阶段 2→4 执行，每一步都带验收。

**不建议**：现在就在服务器上 `cargo build`。293 个包 + 1.5G 可用内存，OOM 概率高，而且每次升级都要重来 30 分钟。

