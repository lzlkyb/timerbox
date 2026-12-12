#!/usr/bin/env sh
# 备份：SQLite 在线备份（.backup 是安全的，不用停服务），gzip 压缩，保留 14 天。
# 用法：./backup.sh    （建议放宿主 cron：17 3 * * * /opt/timerbox/backup.sh）
set -eu
cd "$(dirname "$0")"

mkdir -p backups
stamp=$(date +%Y%m%d-%H%M%S)
tmp="backups/timerbox-$stamp.db"

# 容器里带了 sqlite3；先备份到数据卷里，再拷出来
docker compose exec -T app sqlite3 /data/timerbox.db ".backup '/data/.backup.db'"
docker compose cp app:/data/.backup.db "$tmp"
docker compose exec -T app rm -f /data/.backup.db

gzip -f "$tmp"
find backups -name 'timerbox-*.db.gz' -mtime +14 -delete
echo "备份完成: $tmp.gz"