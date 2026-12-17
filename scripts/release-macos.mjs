#!/usr/bin/env node
/**
 * 单独补发 macOS 版。
 *
 * 正常发版默认只发 Windows：发版时答「要」会在 tag 注解里写 `macos=true`，
 * 由 build.yml 同一次构建一起打 macOS 包。如果当时没发，用这个脚本对已有
 * Release 的 tag 触发 build.yml（workflow_dispatch -f macos=true）：只重新
 * 构建 universal 包，把它并入该 tag 已有 Release 的清单并同步 Gitee 镜像，
 * 不动 Windows 附件与 Release 状态。
 *
 * 用法：
 *   npm run release:mac                 # 用当前 Cargo.toml 版本对应的 tag
 *   npm run release:mac -- --tag v0.3.2
 *   npm run release:mac -- --watch      # 触发后等待运行结束
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const CARGO = path.join(root, "src-tauri", "Cargo.toml");

const argv = process.argv.slice(2);
const hasFlag = (name) => argv.includes(name);
function opt(name) {
  const i = argv.indexOf(name);
  if (i < 0) return undefined;
  const value = argv[i + 1]?.trim();
  if (!value || value.startsWith("--")) fail(`${name} 缺少参数值。`);
  return value;
}

function fail(message) {
  console.error(`\x1b[31m[RELEASE ERROR]\x1b[0m ${message}`);
  process.exit(1);
}

export function tagFor(version) {
  return `v${version.replace(/^v/, "")}`;
}

export function backfillArgs(tag) {
  return ["workflow", "run", "build.yml", "--ref", tag, "-f", "macos=true"];
}

function cargoVersion() {
  const text = fs.readFileSync(CARGO, "utf8").replace(/\r\n/g, "\n");
  const match = /^version\s*=\s*"([^"]+)"/m.exec(text);
  if (!match) fail("Cargo.toml 里找不到 version 字段");
  return match[1];
}

function run(command, args, options = {}) {
  return execFileSync(command, args, { cwd: root, ...options });
}

function main() {
  const tag = opt("--tag") ?? tagFor(cargoVersion());
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) {
    fail(`tag 必须是 vX.Y.Z 形式，收到 ${tag}`);
  }
  try {
    run("git", ["rev-parse", "--verify", "--quiet", `refs/tags/${tag}`], { stdio: "ignore" });
  } catch {
    fail(`本地找不到 tag ${tag}：先发对应版本（npm run release），或确认 tag 已打。`);
  }
  try {
    run("gh", ["release", "view", tag, "--json", "isDraft"], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  } catch {
    fail(`GitHub 上找不到 Release ${tag}：请先发 Windows 版，再补发 macOS。`);
  }

  console.log(`触发 build.yml 补发 macOS：tag=${tag}（macos=true）`);
  run("gh", backfillArgs(tag), { stdio: "inherit" });
  console.log("已触发。查看进度：gh run list --workflow build.yml");
  if (hasFlag("--watch")) {
    // workflow_dispatch 触发的运行排队需要一个往返，稍等再取 id。
    // 不用 sleep 命令：Windows 上没有独立的 sleep 可执行文件。
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 3000);
    const id = run(
      "gh",
      [
        "run",
        "list",
        "--workflow",
        "build.yml",
        "--branch",
        tag,
        "--limit",
        "1",
        "--json",
        "databaseId",
        "--jq",
        ".[0].databaseId",
      ],
      { encoding: "utf8" },
    ).trim();
    if (!id) fail("没找到刚触发的运行，请手动查看 Actions 页面。");
    run("gh", ["run", "watch", id, "--exit-status"], { stdio: "inherit" });
  }
}

const direct = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (direct) main();
