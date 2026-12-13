#!/usr/bin/env node
// 浏览器端到端：单独一条线。
//
// 为什么要单独跑，而不是并进 `check`：
//  1. 只能串行。用例之间共享进程级全局状态，`--test-threads` 一开就几乎全红
//     （实测 4 线程 20 个用例红 17 个），所以没有「并行压时间」这条路。
//  2. 20 个用例串行约 3~5 分钟，且要真起无头浏览器。并进 `check` 会把每次 push
//     的门禁从 2 分钟拖到 8 分钟以上，而 `check` 的价值是「几十秒内告诉你能
//     不能推」。
//  3. 浏览器与 CDP 都在外部进程里，偶发卡顿会让个别用例超时——这类抖动重跑
//     一轮通常就过。但**不许吞失败**：两轮都红就是红，两轮日志都打出来。
//
// 用法：
//   node scripts/run-e2e.mjs            # 最多两轮
//   node scripts/run-e2e.mjs --attempts=1
//   node scripts/run-e2e.mjs --deadline=900

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_ATTEMPTS = 2;
const DEFAULT_DEADLINE = 900;

/** 从 argv 里取 `--name=value` 形式的数字参数，非法就退回默认值。 */
export function numericArg(argv, name, fallback) {
  const hit = argv.find((arg) => arg.startsWith(`--${name}=`));
  if (!hit) return fallback;
  const value = Number.parseInt(hit.slice(name.length + 3), 10);
  return Number.isFinite(value) && value > 0 ? value : fallback;
}

function main(argv) {
  const attempts = numericArg(argv, "attempts", DEFAULT_ATTEMPTS);
  const deadline = numericArg(argv, "deadline", DEFAULT_DEADLINE);

  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    console.log(`\n===== 浏览器端到端：第 ${attempt}/${attempts} 轮 =====`);
    const result = spawnSync(
      "cargo",
      ["test", "checkin::e2e", "--", "--test-threads=1"],
      {
        cwd: path.join(root, "src-tauri"),
        stdio: "inherit",
        env: { ...process.env, TIMERBOX_BROWSER_TESTS: "1" },
        shell: process.platform === "win32",
        // 单轮硬上限：测试内部另有看门狗，这里再兜一层，防止整个 job 挂死
        timeout: deadline * 1000,
      },
    );
    if (result.status === 0) {
      console.log(`\n✅ 浏览器端到端通过（第 ${attempt} 轮）`);
      return 0;
    }
    if (result.error?.code === "ETIMEDOUT") {
      console.error(`\n⏱  第 ${attempt} 轮超过 ${deadline} 秒被终止`);
    } else {
      console.error(`\n❌ 第 ${attempt} 轮失败（exit ${result.status}）`);
    }
  }
  console.error(`\n❌ 浏览器端到端 ${attempts} 轮都没过。上面的日志是全部输出。`);
  return 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  process.exit(main(process.argv.slice(2)));
}
