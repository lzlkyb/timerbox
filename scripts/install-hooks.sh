#!/bin/sh
# 安装 git 钩子到 .git/hooks/。
#
# 为什么不直接把脚本写进 .git/hooks：那是 git 内部目录，不进版本控制，
# 换台机器克隆下来就没有了。放在 .githooks/ 里随仓库走，装一次即可。
set -e

cd "$(git rev-parse --show-toplevel)"

mkdir -p .git/hooks
for hook in .githooks/*; do
  [ -f "$hook" ] || continue
  name=$(basename "$hook")
  cp "$hook" ".git/hooks/$name"
  chmod +x ".git/hooks/$name"
  echo "已安装 $name"
done

echo ""
echo "完成。跳过门禁用 git push --no-verify"