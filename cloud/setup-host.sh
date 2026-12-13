#!/usr/bin/env bash
# TimerBox 云端：宿主机 Caddy + 应用容器
#
# 这个脚本只做「装基础环境」这一步，不涉及业务配置。
# 在服务器上以 ubuntu 用户执行，会多次 sudo。
#
# 用法：
#   bash setup-host.sh          # 装 Caddy（宿主机）+ Docker + 调优
#
# 前置：安全组已放通 443（80 可选）

set -euo pipefail

step() { printf '\n\033[1;36m── %s ──\033[0m\n' "$*"; }
ok()   { printf '  \033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '  \033[33m!\033[0m %s\n' "$*"; }

# ── 1. 确认系统 ────────────────────────────────────────────────
step "1/6 检查系统"
. /etc/os-release
echo "  系统：$PRETTY_NAME  内核 $(uname -r)"
echo "  内存：$(free -m | awk '/^Mem:/{print $2" MB"}')  磁盘可用：$(df -h / | awk 'NR==2{print $4}')"
if [ "$VERSION_CODENAME" != "resolute" ]; then
  warn "非 Ubuntu 26.04 (resolute)，apt 源路径可能需要调整"
fi

# ── 2. 装 Caddy（宿主机）──────────────────────────────────────
step "2/6 安装 Caddy（宿主机 systemd）"
if command -v caddy >/dev/null; then
  ok "已安装：$(caddy version | head -1)"
else
  sudo apt install -y debian-keyring debian-archive-keyring apt-transport-https curl gnupg
  curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' \
    | sudo gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
  curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' \
    | sudo tee /etc/apt/sources.list.d/caddy-stable.list >/dev/null
  sudo apt update
  sudo apt install -y caddy
  ok "安装完成：$(caddy version | head -1)"
fi

# ── 3. 装 Docker ───────────────────────────────────────────────
step "3/6 安装 Docker"
if command -v docker >/dev/null; then
  ok "已安装：$(docker --version)"
else
  # 🔴 get.docker.com 在这台机器上不通（实测 000），必须走 apt 源
  sudo install -m 0755 -d /etc/apt/keyrings
  curl -fsSL https://download.docker.com/linux/ubuntu/gpg \
    | sudo gpg --dearmor -o /etc/apt/keyrings/docker.gpg
  sudo chmod a+r /etc/apt/keyrings/docker.gpg
  echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/docker.gpg] https://mirrors.tencent.com/docker-ce/linux/ubuntu ${VERSION_CODENAME} stable" \
    | sudo tee /etc/apt/sources.list.d/docker.list >/dev/null
  sudo apt update
  sudo apt install -y docker-ce docker-ce-cli containerd.io docker-compose-plugin
  sudo usermod -aG docker "$USER"
  ok "安装完成：$(docker --version)"
  warn "docker 组权限需要重新登录才生效（或执行 newgrp docker）"
fi

# ── 4. Docker 调优 ─────────────────────────────────────────────
step "4/6 配置 Docker（镜像加速 + 日志上限 + 关 userland-proxy）"
sudo mkdir -p /etc/docker
sudo tee /etc/docker/daemon.json >/dev/null <<'EOF'
{
  "registry-mirrors": [
    "https://mirror.ccs.tencentyun.com",
    "https://docker.m.daocloud.io"
  ],
  "userland-proxy": false,
  "log-driver": "json-file",
  "log-opts": { "max-size": "10m", "max-file": "2" }
}
EOF
sudo systemctl restart docker
sleep 2
if sudo docker info 2>/dev/null | grep -A2 "Registry Mirrors" | grep -q tencent; then
  ok "镜像加速器已生效"
else
  warn "镜像加速器未生效，检查 /etc/docker/daemon.json"
fi
# 验证真的能拉镜像（Docker Hub 在这台机器不通，必须走加速器）
if timeout 90 sudo docker pull hello-world >/dev/null 2>&1; then
  ok "镜像拉取正常"
else
  warn "docker pull 失败，检查加速器"
fi

# ── 5. zram ────────────────────────────────────────────────────
step "5/6 配置 zram（2G 内存必需）"
if ! dpkg -l | grep -q zram-tools; then
  sudo apt install -y zram-tools
fi
echo "ALGO=zstd
PERCENT=50" | sudo tee /etc/default/zramswap >/dev/null
sudo systemctl restart zramswap 2>/dev/null || sudo systemctl start zramswap
sleep 1
if swapon --show | grep -q zram; then
  ok "zram 已启用：$(swapon --show | grep zram | awk '{print $1" "$3}')"
else
  warn "zram 未生效，检查 systemctl status zramswap"
fi

# ── 6. 目录与 Caddy 配置位置 ───────────────────────────────────
step "6/6 建立目录"
sudo mkdir -p /opt/timerbox/{data,secrets,backups}
sudo chown -R 10001:10001 /opt/timerbox/data
ok "/opt/timerbox/{data,secrets,backups}"

cat <<'NEXT'

════════════════════════════════════════════════════════════
基础环境就绪。接下来：

1) 传 Caddyfile 上来
   scp cloud/Caddyfile ubuntu@43.143.88.91:/tmp/Caddyfile
   sudo cp /tmp/Caddyfile /etc/caddy/Caddyfile
   sudo caddy validate --config /etc/caddy/Caddyfile
   sudo systemctl reload caddy

2) 传 compose 与 .env
   scp cloud/docker-compose.yml cloud/.env ubuntu@43.143.88.91:/opt/timerbox/

3) 生成主密钥（只在服务器上生成）
   sudo openssl rand -out /opt/timerbox/secrets/master.key 32
   sudo chmod 400 /opt/timerbox/secrets/master.key
   sudo chown 10001:10001 /opt/timerbox/secrets/master.key

4) 起应用
   cd /opt/timerbox && sudo docker compose up -d

5) 验收
   docker compose ps
   curl -I https://timerbox.ccbridges.xyz
════════════════════════════════════════════════════════════
NEXT
