#!/usr/bin/env sh
# 宿主机执行，路径和 cron 示例见 ops/备份恢复.md。
set -eu
exec python3 -I "$(dirname "$0")/ops/backup.py" "$@"
