#!/usr/bin/env node
/**
 * 判断一次失败的发布构建是不是「runner 容量取消」造成的，值不值得自动重跑。
 *
 * 背景：macOS universal 打包要编译两个架构，耗时约 14 分钟；GitHub 的 macOS
 * runner 容量不足时会把排队中的 job 直接取消（2026-12-16 v0.3.0、2026-12-17
 * v0.3.1 两次都这样）。以前要等人工发现再 rerun，白白多等 15 分钟。
 *
 * 规则刻意保守 —— 只重跑「纯取消、零失败」的运行：
 *   - 只要有任何一个 job 结论是 failure，就是真失败（测试挂了、签名错、上传失败），
 *     自动重跑只会把红变绿还是绿？都不会，只会浪费一次构建并掩盖问题；
 *   - 取消数必须大于 0，否则没什么可重跑的；
 *   - 尝试次数达到上限（默认 3）就停，避免 runner 持续没容量时无限重跑烧额度。
 *
 * 用法：
 *   node scripts/retry-release.mjs --failed 0 --cancelled 1 --attempt 1
 *   输出 rerun / stop 以及原因；退出码 0（判定本身不是错误）。
 */

const MAX_ATTEMPTS = 3;

/** 纯函数：给出是否重跑。`attempt` 是当前是第几次尝试（1 起）。 */
export function shouldRetry({ failed, cancelled, attempt, maxAttempts = MAX_ATTEMPTS }) {
  const fails = Number(failed) || 0;
  const cancels = Number(cancelled) || 0;
  const n = Number(attempt) || 1;
  if (fails > 0) {
    return { action: "stop", reason: `存在 ${fails} 个真实失败的 job，不是容量取消，不自动重跑` };
  }
  if (cancels <= 0) {
    return { action: "stop", reason: "没有被取消的 job，无需重跑" };
  }
  if (n >= maxAttempts) {
    return { action: "stop", reason: `已是第 ${n} 次尝试（上限 ${maxAttempts}），不再自动重跑，请人工检查` };
  }
  return { action: "rerun", reason: `${cancels} 个 job 被容量取消、无真实失败，触发第 ${n + 1} 次尝试` };
}

function argValue(argv, name) {
  const i = argv.indexOf(`--${name}`);
  return i >= 0 ? argv[i + 1] : undefined;
}

function main(argv) {
  const verdict = shouldRetry({
    failed: argValue(argv, "failed"),
    cancelled: argValue(argv, "cancelled"),
    attempt: argValue(argv, "attempt"),
  });
  console.log(verdict.reason);
  console.log(`action=${verdict.action}`);
  return 0;
}

if (process.argv[1] && process.argv[1].endsWith("retry-release.mjs")) {
  process.exit(main(process.argv.slice(2)));
}
