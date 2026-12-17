#!/usr/bin/env node
/**
 * release.mjs — 一键发版。
 *
 * 用法：
 *   npm run release -- --patch              # 0.2.2 → 0.2.3
 *   npm run release -- --minor              # 0.2.2 → 0.3.0
 *   npm run release -- --major              # 0.2.2 → 1.0.0
 *   npm run release -- --version 0.3.0      # 显式指定
 *   npm run release -- --patch --dry-run    # 只打印将要做什么，不改任何文件
 *   npm run release -- --patch --yes        # 非交互：自动确认 commit / tag / push
 *   npm run release -- --patch --skip-tests # 跳过门禁（不推荐）
 *
 * macOS（默认不发）：
 *   npm run release -- --patch              # 只发 Windows（默认）
 *   npm run release -- --patch --mac        # 同时发 macOS
 *   npm run release -- --patch --no-mac     # 不询问，明确只发 Windows
 *   非交互（--yes / 管道）默认不发 macOS。要单独补发 macOS：
 *   npm run release:mac -- --tag v0.3.2
 *
 * 强制更新（默认关闭）：
 *   npm run release -- --patch --force              # min = 本次版本
 *   npm run release -- --patch --force --min 0.3.0  # 只锁 < 0.3.0
 *   npm run release -- --patch --force --grace 1    # 缓冲天数（默认 1）
 *   npm run release -- --patch --force --message "…"
 *
 *   不带 --force 时**每次都把 release-policy.json 重写成 { enforced: false }**。
 *   「上一次发过强制、这次忘了关」不可能发生 —— 默认值由脚本保证，不靠人记。
 *
 * ## 为什么要有这个脚本
 *
 * 发版原本是 8 个手工步骤：改 Cargo.toml、跑 sync-version、把 CHANGELOG 的
 * [Unreleased] 改成正式版本段、重新生成 changelog.generated.ts、插 README 版本表、
 * 跑门禁、commit、tag、push。漏一步的现象往往要到构建或用户端才暴露（比如忘了
 * 重新生成，本地对、推上去 CI 覆盖成旧的），回滚成本远高于多写这一步。
 *
 * ## 为什么发布说明只认手写的 [Unreleased]
 *
 * 拿 git log 按 feat/fix 前缀分类生成条目，产出的是「docs: 补充变更」这种开发者
 * 干条目，而且每版都得发完再手工 amend。用户向的说明必须是人写的，
 * `check-release-notes.mjs` 把「小白能看懂」变成了硬闸。
 */

import fs from "node:fs";
import path from "node:path";
import readline from "node:readline/promises";
import { stdin as input, stdout as output } from "node:process";
import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import { validateChangelog } from "./check-release-notes.mjs";
import { problemsWith } from "./check-cloud-origin.mjs";
import { releaseTagMessage } from "./release-scope.mjs";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const CARGO = path.join(root, "src-tauri", "Cargo.toml");
const CHANGELOG = path.join(root, "CHANGELOG.md");
const README = path.join(root, "README.md");
const POLICY = path.join(root, "release-policy.json");

// ---------- 参数 ----------
const argv = process.argv.slice(2);
const hasFlag = (name) => argv.includes(name);
function opt(name) {
  const i = argv.indexOf(name);
  if (i < 0) return undefined;
  const value = argv[i + 1]?.trim();
  if (!value || value.startsWith("--")) fail(`${name} 缺少参数值。`);
  return value;
}

const DRY_RUN = hasFlag("--dry-run");
const YES = hasFlag("--yes");
const SKIP_TESTS = hasFlag("--skip-tests");
const FORCE = hasFlag("--force");
const INCLUDE_MAC_ARG = hasFlag("--mac");
const EXCLUDE_MAC_ARG = hasFlag("--no-mac");
if (INCLUDE_MAC_ARG && EXCLUDE_MAC_ARG) {
  fail("--mac 与 --no-mac 不能同时用。");
}
const FORCE_MIN = opt("--min");
const FORCE_GRACE = opt("--grace");
const FORCE_MESSAGE = opt("--message");

if (!FORCE && (FORCE_MIN || FORCE_GRACE !== undefined || FORCE_MESSAGE)) {
  // 静默忽略会让「我明明写了 --min」变成一次悄悄不生效的强制发布
  fail("--min / --grace / --message 只用于强制发版，请同时加 --force。");
}
const GRACE_DAYS = FORCE_GRACE === undefined ? 1 : Number(FORCE_GRACE);
if (!Number.isFinite(GRACE_DAYS) || GRACE_DAYS < 0) fail("--grace 必须是不小于 0 的天数。");

let bump = null;
const explicit = opt("--version");
if (hasFlag("--patch")) bump = "patch";
else if (hasFlag("--minor")) bump = "minor";
else if (hasFlag("--major")) bump = "major";
if (!bump && !explicit) bump = "patch";

// ---------- 工具 ----------
function fail(message) {
  console.error(`\x1b[31m[RELEASE ERROR]\x1b[0m ${message}`);
  process.exit(1);
}
function step(message) {
  console.log(`\n\x1b[36m▸ ${message}\x1b[0m`);
}
function run(command, args = []) {
  console.log(`\x1b[35m$ ${command} ${args.join(" ")}\x1b[0m`);
  if (DRY_RUN) return "";
  return execFileSync(command, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
}

/**
 * 读文本并统一成 LF。
 *
 * 必须做：Windows 上工作区是 CRLF，而 `^##\s+\[Unreleased\]\s*$` 里 `$` 只认
 * 字符串真正的结尾 —— 带 `\r` 的行匹配不上，结果是**静默丢段**而不是报错。
 */
function readText(file) {
  return fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n");
}
function writeText(file, text) {
  if (DRY_RUN) {
    console.log(`  （dry-run：不改 ${path.relative(root, file)}）`);
    return;
  }
  fs.writeFileSync(file, text, "utf8");
}

function cargoVersion() {
  const match = /^version\s*=\s*"([^"]+)"/m.exec(readText(CARGO));
  if (!match) fail("Cargo.toml 里找不到 version 字段");
  return match[1];
}

/**
 * pre-push 快通道的签名：与 `.githooks/pre-push` 里的
 *   printf '%s\n' "$SHAS" | git hash-object --stdin
 * 完全一致（SHAS 是去重、排序后的本地 sha 列表）。
 * 这里直接算 git blob 的 sha1，避免再 spawn 一次 git。
 */
export function prepushSignature(shas) {
  const text = [...new Set(shas)].sort().map((sha) => `${sha}\n`).join("");
  const bytes = Buffer.from(text, "utf8");
  return crypto.createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex");
}

/**
 * 把「这组提交已经在本机验过」记进 .git/timerbox-prepush-verified，
 * 让 release.mjs 之后的两次 push 直接走快通道，不再重复跑 clippy 与 cargo test。
 * 记录格式与 pre-push 读写的一致：每行一个签名，最多留 20 行。
 */
function recordPrePushVerified(shas) {
  try {
    const gitDir = execFileSync("git", ["rev-parse", "--git-dir"], {
      cwd: root,
      encoding: "utf8",
    }).trim();
    const file = path.resolve(root, gitDir, "timerbox-prepush-verified");
    const sig = prepushSignature(shas);
    const previous = fs.existsSync(file)
      ? fs.readFileSync(file, "utf8").split("\n").filter((line) => line && line !== sig)
      : [];
    const lines = [sig, ...previous].slice(0, 20);
    fs.writeFileSync(file, `${lines.join("\n")}\n`, "utf8");
    console.log(`  ⚡ 已记账：这组提交本机已验过（${shas.join(" / ")}）`);
  } catch (error) {
    // 记账只是优化：失败就退回正常门禁，不影响发版
    console.warn(`  ⚠ 未能写入 pre-push 快通道记录：${error.message}`);
  }
}

export function bumpVersion(current, type, next) {
  if (next) return next.replace(/^v/, "");
  const [a, b, c] = current.split(".").map(Number);
  if (type === "major") return `${a + 1}.0.0`;
  if (type === "minor") return `${a}.${b + 1}.0`;
  return `${a}.${b}.${c + 1}`;
}

/** 语义比较：返回 -1 / 0 / 1。只认 x.y.z。 */
export function compareVersion(a, b) {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  for (let i = 0; i < 3; i += 1) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff) return diff > 0 ? 1 : -1;
  }
  return 0;
}

function today() {
  return new Date().toISOString().slice(0, 10);
}

async function ask(question, fallback) {
  if (YES) return fallback;
  // 非 TTY（CI / 管道）不交互：在空 stdin 上开 readline 会抛，整段流程就断了
  if (!process.stdin.isTTY) return fallback;
  const rl = readline.createInterface({ input, output });
  try {
    const answer = (await rl.question(`\x1b[36m${question}\x1b[0m `)).trim();
    return answer || fallback;
  } finally {
    rl.close();
  }
}

// ---------- 文档改写 ----------
/**
 * 把 `## [Unreleased]` 改成正式版本段。段内内容原样保留。
 *
 * 只改标题行，不重排小节：手写的内容一旦被脚本重新组织，就没人敢再手改了。
 */
export function promoteUnreleased(text, version, date) {
  const lines = text.split("\n");
  const start = lines.findIndex((line) => /^##\s+\[?Unreleased\]?\s*$/i.test(line));
  if (start < 0) return null;
  lines[start] = `## [${version}] - ${date}`;
  return lines.join("\n");
}

/** 从 Unreleased 段取「更新摘要」那句，给 README 的版本表用。 */
export function summaryOf(text) {
  const lines = text.split("\n");
  const start = lines.findIndex((line) => /^##\s+\[?Unreleased\]?\s*$/i.test(line));
  if (start < 0) return "";
  let inSummary = false;
  for (let i = start + 1; i < lines.length; i += 1) {
    if (/^##\s/.test(lines[i])) break;
    if (/^###\s+更新摘要\s*$/.test(lines[i])) {
      inSummary = true;
      continue;
    }
    if (inSummary && /^###\s/.test(lines[i])) break;
    if (inSummary && lines[i].trim()) return lines[i].trim();
  }
  return "";
}

/**
 * 在 README 的版本表里插一行（表头分隔行之后，即最新在上）。
 *
 * 表格由 `npm run release` 维护，人不该手改 —— 手改的那行下次发版会与 CHANGELOG
 * 不一致，而两处说法不一时用户只会信其中一个。
 */
export function insertVersionRow(text, version, date, summary) {
  const lines = text.split("\n");
  const header = lines.findIndex((line) => /^\|\s*版本\s*\|/.test(line));
  if (header < 0) return null;
  let divider = -1;
  for (let i = header + 1; i < lines.length; i += 1) {
    if (/^\|\s*-{3,}/.test(lines[i])) {
      divider = i;
      break;
    }
    if (!lines[i].startsWith("|")) break;
  }
  if (divider < 0) return null;
  // 摘要里出现竖线会把表格撑坏，换成全角
  const safe = summary.replace(/\|/g, "｜");
  lines.splice(divider + 1, 0, `| v${version} | ${date} | ${safe} |`);
  return lines.join("\n");
}

function writePolicy(enforced, min) {
  const payload = enforced
    ? { enforced: true, min, message: FORCE_MESSAGE ?? `请更新到 v${min} 或更高版本后继续使用。`, grace: GRACE_DAYS }
    : { enforced: false };
  writeText(POLICY, `${JSON.stringify(payload, null, 2)}\n`);
  return payload;
}

// ---------- 主流程 ----------
/** 发版提交只碰这些文件。顺序固定，便于 review 与回滚。 */
const RELEASE_FILES = [
  "CHANGELOG.md",
  "README.md",
  "release-policy.json",
  "src-tauri/Cargo.toml",
  "src-tauri/Cargo.lock",
  "src-tauri/tauri.conf.json",
  "package.json",
  "src/changelog.generated.ts",
];

async function main() {
  const current = cargoVersion();
  const next = bumpVersion(current, bump, explicit);
  if (!/^\d+\.\d+\.\d+$/.test(next)) fail(`发布版本必须是 X.Y.Z，收到 ${next}`);
  if (compareVersion(next, current) <= 0) {
    fail(`新版本 ${next} 必须高于当前 ${current}`);
  }
  if (FORCE_MIN) {
    const min = FORCE_MIN.replace(/^v/, "");
    if (compareVersion(min, next) > 0) {
      // 要求用户升到一个还不存在的版本：所有人被锁死，且「更新到最新」也解除不了
      fail(`--min (${min}) 高于本次版本 (${next})，会把所有用户锁在一个装不到的版本上。`);
    }
  }
  console.log(`\x1b[32m发版计划：\x1b[0m ${current} → ${next}${DRY_RUN ? "（dry-run）" : ""}`);

  // 暂存区必须先干净：下面虽然按路径 add，但 `git commit` 在不带 --only 时会把
  // **整个暂存区**一起提交 —— 另一个会话刚 add 的文件、构建钩子回写的生成物
  // 都会混进发版提交，事后很难拆干净。这里提前拦住，让人先处理掉。
  if (!DRY_RUN) {
    const staged = execFileSync("git", ["diff", "--cached", "--name-only"], {
      cwd: root,
      encoding: "utf8",
    }).trim();
    if (staged) {
      fail(
        `暂存区已有改动，先处理再发版：\n${staged
          .split("\n")
          .map((file) => `  - ${file}`)
          .join("\n")}`,
      );
    }
  }

  // 0. 门禁先过，且必须在改任何文件之前：不合格就一个字节都不动，
  //    避免留下「版本号已 bump、发布说明却没写」的半成品。
  step("校验默认云端地址");
  // 构建时没传这个变量，装出来的客户端会指到示例域名 —— 构建不报错，用户点
  // 「测试连接」拿到 DNS 错误。CI 的 preflight 也会拦，但本地手工发版同样要拦。
  {
    const problems = problemsWith(process.env.TIMERBOX_CLOUD_ORIGIN);
    if (problems.length) {
      fail(`TIMERBOX_CLOUD_ORIGIN 不能用于发布：\n  ${problems.join("\n  ")}`);
    }
    console.log(`  ✅ ${process.env.TIMERBOX_CLOUD_ORIGIN.trim()}`);
  }

  step("校验 CHANGELOG 的 [Unreleased]");
  const source = readText(CHANGELOG);
  const verdict = validateChangelog(source, { stage: "unreleased", file: "CHANGELOG.md" });
  if (verdict.status === "skipped") {
    fail("CHANGELOG.md 里没有 [Unreleased] 段。发版前先把这一版的用户向说明写进去。");
  }
  if (verdict.status === "failed") {
    fail(`[Unreleased] 不合格：\n  ${verdict.problems.join("\n  ")}`);
  }
  console.log(`  ✅ ${verdict.items} 条，摘要 ${verdict.summary.length} 字`);

  // macOS 默认不发：交互发版时问一句，非交互 / --yes 默认不发，--mac 强制带上。
  let includeMacos = false;
  if (INCLUDE_MAC_ARG) {
    includeMacos = true;
  } else if (!EXCLUDE_MAC_ARG && !DRY_RUN) {
    const answer = await ask(
      "这次一起发 macOS 版吗？（y/N，之后也可用 npm run release:mac 单独补发）",
      "n",
    );
    includeMacos = /^y(es)?$/i.test(answer.trim());
  }
  console.log(
    `  本次平台：${includeMacos ? "Windows + macOS" : "仅 Windows（macOS 默认不发，可之后单独补发）"}`,
  );

  const date = today();
  const summary = summaryOf(source);
  const promoted = promoteUnreleased(source, next, date);
  if (!promoted) fail("没能把 [Unreleased] 改成正式版本段");

  step(`把 [Unreleased] 改成 ## [${next}] - ${date}`);
  writeText(CHANGELOG, promoted);

  step("在 README 版本表插一行");
  const readme = readText(README);
  const withRow = insertVersionRow(readme, next, date, summary);
  if (!withRow) fail("README.md 里找不到版本表（以 `| 版本 |` 开头的表头）");
  writeText(README, withRow);

  step("同步版本号（Cargo.toml 是真源）");
  // 先改 Cargo.toml，再让它把另外两处同步过去
  if (!DRY_RUN) {
    const bumped = readText(CARGO).replace(
      /^version\s*=\s*"([^"]+)"/m,
      `version = "${next}"`,
    );
    fs.writeFileSync(CARGO, bumped, "utf8");
  }
  run("node", ["scripts/sync-version.mjs"]);

  step("重新生成更新历史的数据源");
  run("node", ["scripts/gen-changelog.mjs"]);

  if (!SKIP_TESTS) {
    step("门禁：类型 / 前端测试 / Rust");
    // 不走 npx：Windows 上 npx 只有 npx.cmd，execFileSync 不会补扩展名，
    // 直接 spawnSync ENOENT，整个发版在门禁这一步断掉（0.2.3 实测踩过）。
    // 直接用 node 跑本地的 JS 入口，跨平台一致。
    run("node", ["node_modules/typescript/bin/tsc", "--noEmit"]);
    run("node", ["node_modules/vitest/vitest.mjs", "run", "--root", "."]);
    run("cargo", ["test", "--manifest-path", "src-tauri/Cargo.toml"]);
    run("cargo", ["clippy", "--manifest-path", "src-tauri/Cargo.toml", "--all-targets", "--", "-D", "warnings"]);
  } else {
    console.log("  ⚠ 已跳过门禁（--skip-tests）");
  }

  step("更新强制更新策略");
  const policy = writePolicy(FORCE, FORCE_MIN ?? next);
  console.log(`  release-policy.json → ${JSON.stringify(policy)}`);

  if (DRY_RUN) {
    console.log("\n\x1b[32mdry-run 结束：没有任何文件被修改。\x1b[0m");
    return;
  }

  step("提交");
  run("git", ["add", "-A", "--", ...RELEASE_FILES]);
  // --only + 路径：只提交这 8 个文件的工作区状态，暂存区里别的改动原样留着。
  // 不带 --only 时哪怕上面按路径 add 过，git 也会把整个暂存区一起提交。
  run("git", ["commit", "--only", "-m", `chore(release): v${next}`, "--", ...RELEASE_FILES]);
  // 必须是 annotated tag（-a）。lightweight tag 不会被 `git push --follow-tags`
  // 带上去 —— 下面两条 push 会显示成功、远端 master 也更新了，但 tag 一动不动，
  // CI 的 tag 触发条件永远不满足，构建压根不会开始。0.2.3 实测踩过：
  // 打完 push 完两个远端都查不到 refs/tags/v0.2.3。
  // 显式推 refs/tags 而不是依赖 --follow-tags，也不让「tag 类型对不对」决定成败。
  // tag 注解正文带上是否发 macOS 的标记，CI 的 preflight 读它决定要不要跑打包。
  run("git", ["tag", "-a", `v${next}`, "-m", releaseTagMessage(next, includeMacos)]);

  // 门禁已经在本机跑过 clippy + cargo test：把提交与 tag 的签名记账，
  // 紧接着的两次 git push 就命中快通道，不再重复跑 5~6 分钟。
  if (!SKIP_TESTS) {
    const commit = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
    const tag = execFileSync("git", ["rev-parse", `v${next}`], { cwd: root, encoding: "utf8" }).trim();
    for (const shas of [[commit], [tag], [commit, tag]]) recordPrePushVerified(shas);
  }

  const push = await ask(`推送到两个远端并推送 tag v${next}？（y/N）`, "y");
  if (push.toLowerCase() !== "y") {
    console.log(
      `\n已提交并打 tag。Push 由你决定：\n` +
        `  git push origin master && git push origin refs/tags/v${next}\n` +
        `  git push gitee master && git push gitee refs/tags/v${next}`,
    );
    return;
  }
  for (const remote of ["origin", "gitee"]) {
    run("git", ["push", remote, "master"]);
    run("git", ["push", remote, `refs/tags/v${next}`]);
  }
  console.log(
    `\n\x1b[32m✅ v${next} 已发版（${includeMacos ? "Windows + macOS" : "仅 Windows"}）。\x1b[0m CI 会构建安装包并生成 updater.json。`,
  );
  if (!includeMacos) {
    console.log(`   macOS 版按需单独补发：npm run release:mac -- --tag v${next}`);
  }
}

// 只在直接运行时执行主流程：被测试 import 时不能改文件、不能跑 git。
const direct = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (direct) main().catch((error) => fail(error.message));
