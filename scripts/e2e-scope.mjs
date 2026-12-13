#!/usr/bin/env node
// 这次改动要不要跑「签到浏览器端到端」。
//
// 为什么需要这个判断：端到端要起真浏览器、串行走 20 个用例，约两分钟。
// 它验的是 `src-tauri` 里签到链路（适配器、浏览器流程、模拟站点），而日常改动
// 大量落在前端、文档、设计稿上 —— 那些文件一个字节都进不了 `cargo test`，
// 每次 push 陪跑两分钟纯属浪费。
//
// 判定方向刻意选成「默认跑」：
//   只有当**每一个**改动文件都落在下面这张「与签到运行时无关」的表里时才跳过。
//   表里没写的路径（`src-tauri`、`scripts`、`.github`、根配置）一律要跑。
//   宁可多跑一次，也不能因为漏列一条路径而让签到链路悄悄失去门禁。
//
// 绝不跳过的情形：打 tag（发布链的 `publish` 依赖这个 job）、手动触发、
// 拿不到可比较的 base（比如首次推送、浅克隆）。这些时候直接返回「跑」。
//
// 用法：
//   node scripts/e2e-scope.mjs --base <sha> --head <sha>
//   node scripts/e2e-scope.mjs --files a.md src/App.tsx
//   node scripts/e2e-scope.mjs --base x --head y --github-output   # 写进 $GITHUB_OUTPUT

import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

/**
 * 与签到运行时无关的路径：改了它们，`cargo test checkin::e2e` 的行为不会变。
 *
 * 前缀匹配（目录）与通配（后缀）两类，`matches` 里分别处理。
 */
export const UNRELATED_PREFIXES = [
  "docs/",
  "design-prototype/",
  "public/",
];

/** 整个 `src/` 是前端（React/TS/CSS）：端到端跑的是 Rust 侧的 lib，不碰它。 */
export const UNRELATED_TREES = ["src/"];

/** 精确路径：改了不影响签到链路。 */
export const UNRELATED_FILES = new Set([
  "index.html",
  "vite.config.ts",
  "vitest.config.ts",
  "tsconfig.json",
  "tsconfig.node.json",
  ".gitignore",
  ".gitattributes",
  "LICENSE",
]);

/** 只按后缀判：文档类。 */
export const UNRELATED_SUFFIXES = [".md"];

/** 单个文件是否与签到运行时无关。 */
export function isUnrelated(file) {
  const p = file.replaceAll("\\", "/").replace(/^\.\//, "");
  if (UNRELATED_FILES.has(p)) return true;
  if (UNRELATED_SUFFIXES.some((s) => p.toLowerCase().endsWith(s))) return true;
  if (UNRELATED_PREFIXES.some((pre) => p.startsWith(pre))) return true;
  if (UNRELATED_TREES.some((pre) => p.startsWith(pre))) return true;
  return false;
}

/**
 * 要不要跑。返回 `{ run, reason, relevant }`。
 *
 * `relevant` 是「必须跑」的文件，用来解释为什么没跳过 —— 日志里能直接看出
 * 是哪条路径触发的，不用回头翻 diff。
 */
export function shouldRun(files) {
  if (files.length === 0) {
    return { run: false, reason: "这次改动没有任何文件（比如空提交）", relevant: [] };
  }
  const relevant = files.filter((f) => !isUnrelated(f));
  if (relevant.length === 0) {
    return {
      run: false,
      reason: `改动的 ${files.length} 个文件都在与签到运行时无关的路径上`,
      relevant,
    };
  }
  return {
    run: true,
    reason: `有 ${relevant.length} 个文件会影响签到链路`,
    relevant,
  };
}

/** 从 argv 里取 `--name=value` 或 `--name value`。 */
function argValue(argv, name) {
  const eq = argv.find((a) => a.startsWith(`--${name}=`));
  if (eq) return eq.slice(name.length + 3);
  const i = argv.indexOf(`--${name}`);
  if (i >= 0 && i + 1 < argv.length && !argv[i + 1].startsWith("--")) {
    return argv[i + 1];
  }
  return undefined;
}

/** `git diff --name-only base...head`；失败或无效 base 时返回 null。 */
export function changedFiles(base, head) {
  if (!base || /^0+$/.test(base)) return null;
  const result = spawnSync("git", ["diff", "--name-only", `${base}...${head}`], {
    cwd: root,
    encoding: "utf8",
  });
  if (result.status !== 0) return null;
  return result.stdout
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
}

function main(argv) {
  // 直传文件列表：本地手工排查用
  const explicit = [];
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--files") {
      for (let j = i + 1; j < argv.length && !argv[j].startsWith("--"); j += 1) {
        explicit.push(argv[j]);
      }
      break;
    }
  }

  let files = explicit;
  if (files.length === 0) {
    const base = argValue(argv, "base");
    const head = argValue(argv, "head") ?? "HEAD";
    const listed = changedFiles(base, head);
    if (listed === null) {
      // 拿不到可比较的 base：宁可白跑两分钟，也不冒险跳过
      console.log("拿不到可比较的 base（首次推送、浅克隆或 tag 推送），默认要跑");
      if (argv.includes("--github-output")) {
        appendFileSync(process.env.GITHUB_OUTPUT ?? "/dev/null", "run=true\n");
      }
      return 0;
    }
    files = listed;
  }

  const verdict = shouldRun(files);
  console.log(verdict.reason);
  for (const f of verdict.relevant.slice(0, 10)) console.log(`  影响签到链路: ${f}`);
  if (verdict.relevant.length > 10) {
    console.log(`  …… 以及另外 ${verdict.relevant.length - 10} 个`);
  }
  console.log(verdict.run ? "→ 要跑端到端" : "→ 跳过端到端");

  if (argv.includes("--github-output")) {
    const out = process.env.GITHUB_OUTPUT;
    if (!out) throw new Error("--github-output 需要 $GITHUB_OUTPUT");
    appendFileSync(out, `run=${verdict.run}\n`);
  }
  return 0;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  process.exit(main(process.argv.slice(2)));
}
