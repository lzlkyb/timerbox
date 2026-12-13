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
 * 所以版本钉在 `rust-toolchain.toml`，其余位置（CI 的 dtolnay action、
 * 云端 Dockerfile 的基础镜像）必须与它一致。人记不住「改版本要改几处」，
 * 交给这道检查。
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

/**
 * 找出 Dockerfile 里所有与 `version` 不一致的 Rust 基础镜像。
 *
 * 只认 `FROM rust:<tag>` 这一种写法（云端 Dockerfile 用的是它）。`rust:1-bookworm`
 * 这种「主版本号」也算不一致 —— Docker 会把它解析成当天最新的 1.x。
 *
 * 返回 `{ line, found }[]`：行号从 1 开始。
 */
export function mismatchedDockerfileVersions(dockerfile, version) {
  const out = [];
  dockerfile.split(/\r?\n/).forEach((line, index) => {
    const match = /^\s*FROM\s+rust:([\w.\-]+)/i.exec(line);
    if (!match) return;
    // rust:1.96.0-bookworm → 1.96.0
    const tag = match[1];
    const ver = /^(\d+\.\d+\.\d+)/.exec(tag)?.[1];
    if (ver !== version) out.push({ line: index + 1, found: tag });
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
  } else {
    for (const { line, found } of bad) {
      problems.push(
        `${path.relative(rootDir, workflowPath)}:${line} 用的是 @${found}，` +
          `rust-toolchain.toml 是 ${version}`,
      );
    }
  }

  // 云端 Dockerfile 的基础镜像。运行时镜像 debian 不在此列，只看 `FROM rust:`。
  const dockerPath = path.join(rootDir, "cloud", "Dockerfile");
  let dockerfile;
  try {
    dockerfile = fs.readFileSync(dockerPath, "utf8");
  } catch (error) {
    return [...problems, `${path.relative(rootDir, dockerPath)}: ${error.message}`];
  }
  const badImages = mismatchedDockerfileVersions(dockerfile, version);
  if (badImages.length === 0) {
    // 同样：找不到 FROM rust: 说明检查失效了（有人改成了别的构建方式）
    if (!/^\s*FROM\s+rust:/im.test(dockerfile)) {
      problems.push(`${path.relative(rootDir, dockerPath)}: 找不到 FROM rust: 基础镜像`);
    }
  } else {
    for (const { line, found } of badImages) {
      problems.push(
        `${path.relative(rootDir, dockerPath)}:${line} 用的是 rust:${found}，` +
          `rust-toolchain.toml 是 ${version}`,
      );
    }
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
