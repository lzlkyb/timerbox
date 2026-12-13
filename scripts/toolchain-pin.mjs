#!/usr/bin/env node
/**
 * toolchain-pin.mjs — 校验「Rust 版本只写在一处，其余位置都跟着它」。
 *
 * ## 为什么需要
 *
 * `stable` 是滚动标签：CI runner 每天现拉，本地是本机上次 `rustup update` 的。
 * 两边都叫 stable，却不是同一个快照 —— clippy 新版新增的 lint 本地完全看不见，
 * 本地门禁全绿、推上去 CI 红，白等一轮。
 *
 * 所以版本钉在 `rust-toolchain.toml`，其余位置（CI 的 dtolnay action、README）
 * 必须与它一致。人记不住「改版本要改几处」，交给这道检查。
 *
 * ## 用法
 *
 *   node scripts/toolchain-pin.mjs          # 校验，不一致退出码 1
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const TOOLCHAIN = path.join(root, "rust-toolchain.toml");
const WORKFLOW = path.join(root, ".github", "workflows", "build.yml");

export function pinnedVersion(toml) {
  const match = /^\s*channel\s*=\s*"([^"]+)"/m.exec(toml);
  return match ? match[1].trim() : null;
}

/**
 * 找出所有与 `version` 不一致的 dtolnay 引用。
 *
 * 返回 `{ line, found }[]`：行号从 1 开始，方便直接贴进 CI 日志。
 */
export function mismatchedWorkflowVersions(workflow, version) {
  const out = [];
  workflow.split(/\r?\n/).forEach((line, index) => {
    const match = /dtolnay\/rust-toolchain@([\w.\-]+)/.exec(line);
    if (match && match[1] !== version) out.push({ line: index + 1, found: match[1] });
  });
  return out;
}

/** 检查结果：空数组 = 一致。 */
export function checkPin(rootDir = root) {
  const problems = [];
  const tomlPath = path.join(rootDir, "rust-toolchain.toml");
  const workflowPath = path.join(rootDir, ".github", "workflows", "build.yml");

  let toml;
  try {
    toml = fs.readFileSync(tomlPath, "utf8");
  } catch (error) {
    return [`${path.relative(rootDir, tomlPath)}: ${error.message}`];
  }
  const version = pinnedVersion(toml);
  if (!version) return [`${path.relative(rootDir, tomlPath)}: 没有 channel 字段`];
  if (version === "stable") {
    return [`${path.relative(rootDir, tomlPath)}: channel 写成了 stable。stable 是滚动标签，钉不住版本。`];
  }

  let workflow;
  try {
    workflow = fs.readFileSync(workflowPath, "utf8");
  } catch (error) {
    return [`${path.relative(rootDir, workflowPath)}: ${error.message}`];
  }
  const bad = mismatchedWorkflowVersions(workflow, version);
  if (bad.length === 0) {
    // 一处都没有也算问题：说明这条检查已经失去意义（workflow 改了写法）
    if (!/dtolnay\/rust-toolchain@/.test(workflow)) {
      problems.push(`${path.relative(rootDir, workflowPath)}: 找不到 dtolnay/rust-toolchain 引用`);
    }
    return problems;
  }
  for (const { line, found } of bad) {
    problems.push(
      `${path.relative(rootDir, workflowPath)}:${line} 用的是 @${found}，` +
        `rust-toolchain.toml 是 ${version}`,
    );
  }
  return problems;
}

const direct = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (direct) {
  const problems = checkPin();
  if (problems.length) {
    console.error(`❌ Rust 版本没对齐：\n  ${problems.join("\n  ")}`);
    process.exit(1);
  }
  console.log(`✅ Rust 版本一致（${pinnedVersion(fs.readFileSync(TOOLCHAIN, "utf8"))}）`);
}
