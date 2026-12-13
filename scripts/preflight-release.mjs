#!/usr/bin/env node
/**
 * preflight-release.mjs — 打 tag 之后的第一道闸，20 秒内跑完，不编译任何东西。
 *
 * ## 为什么需要它（抄自 cc-bridge 的 preflight，但断言按本项目改）
 *
 * 这三类错误以前只有「本地 release.mjs」拦得住，而 `git push --no-verify`、
 * 在开发分支上打 tag、手工改版本号都能绕过去。绕过去之后的表现是：先白烧
 * 十分钟编译，然后在发布段某一步炸出来；更糟的是**静默发一份版本号对不上 tag
 * 的产物** —— 客户端拿它做版本比较，从此再也检测不到更新。
 *
 * ## 三条断言
 *
 *  1. tag 形如 `vX.Y.Z`（预发布标签一律不发，免得客户端按 semver 比较时行为不定）
 *  2. Cargo.toml / tauri.conf.json / package.json 三处版本号一致，且等于 tag
 *  3. CHANGELOG.md 有这一版，且整段通过用户向门禁（check-release-notes）
 *
 * 第 4 条「tag 指向的提交必须在 master 历史里」需要 git 对象，放在 workflow
 * 的 shell 步骤里做；本脚本保持纯文件校验，好在本地与测试里直接跑。
 *
 * ## 用法
 *
 *   node scripts/preflight-release.mjs                  # CI：读 GITHUB_REF_NAME
 *   node scripts/preflight-release.mjs --expect v0.2.2  # 本地手动验
 *   node scripts/preflight-release.mjs --expect v0.2.2 --root /tmp/fixture
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { validateChangelog } from "./check-release-notes.mjs";

const STABLE_TAG = /^v(\d+)\.(\d+)\.(\d+)$/;

function readText(file) {
  // 统一 LF：Windows 工作区是 CRLF，正则里的 `$` 只认真正的行尾
  return fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n");
}

/** 版本号只认 `version = "x.y.z"` 这一行，避免误抓 [dependencies] 里的版本。 */
export function readCargoVersion(root) {
  const text = readText(path.join(root, "src-tauri", "Cargo.toml"));
  const match = /^version\s*=\s*"([^"]+)"/m.exec(text);
  return match ? match[1] : null;
}

export function readJsonVersion(root, relative) {
  try {
    return JSON.parse(readText(path.join(root, relative))).version ?? null;
  } catch {
    return null;
  }
}

/**
 * 校验整套前置条件。返回 { version, problems }，problems 为空才算通过。
 * 不抛异常：调用方（CLI / 测试）自己决定怎么报。
 */
export function checkRelease({ root, expect } = {}) {
  const problems = [];
  const wanted = (expect ?? "").trim().replace(/^v/, "");

  if (!/^\d+\.\d+\.\d+$/.test(wanted)) {
    // 没有 expect 时只做「三处一致」，用于本地随手验；CI 一定带 tag
    if (wanted) problems.push(`tag/--expect 不是 vX.Y.Z 形式：${expect}`);
  }

  const versions = {
    "Cargo.toml": readCargoVersion(root),
    "tauri.conf.json": readJsonVersion(root, "src-tauri/tauri.conf.json"),
    "package.json": readJsonVersion(root, "package.json"),
  };
  for (const [name, value] of Object.entries(versions)) {
    if (!value) problems.push(`${name} 里找不到 version 字段`);
  }
  const distinct = [...new Set(Object.values(versions).filter(Boolean))];
  if (distinct.length > 1) {
    problems.push(
      "三处版本号不一致：" +
        Object.entries(versions).map(([n, v]) => `${n}=${v ?? "?"}`).join(" / "),
    );
  }
  const version = versions["Cargo.toml"] ?? distinct[0] ?? "";

  if (wanted && version && version !== wanted) {
    problems.push(`版本号 ${version} 与 tag v${wanted} 不一致`);
  }

  // CHANGELOG 必须已经有这一版：发版脚本会先把 [Unreleased] 搬成正式段再打 tag，
  // 所以 tag 时缺段 = 发布说明根本没写，Release 页面与更新弹框都会空着。
  const changelogFile = path.join(root, "CHANGELOG.md");
  if (!fs.existsSync(changelogFile)) {
    problems.push("找不到 CHANGELOG.md");
  } else if (version) {
    const verdict = validateChangelog(readText(changelogFile), {
      version,
      stage: "release",
      file: "CHANGELOG.md",
    });
    if (verdict.status !== "ok") problems.push(...verdict.problems);
  }

  return { version, problems };
}

function main(argv) {
  const arg = (name, fallback) => {
    const hit = argv.find((a) => a.startsWith(`--${name}=`));
    if (hit) return hit.slice(name.length + 3);
    const idx = argv.indexOf(`--${name}`);
    return idx >= 0 ? argv[idx + 1] : fallback;
  };
  const root = arg("root", path.join(path.dirname(fileURLToPath(import.meta.url)), ".."));
  const expect = arg("expect", process.env.GITHUB_REF_NAME || "");

  if (expect && !STABLE_TAG.test(expect)) {
    console.error(`❌ ${expect} 不是 vX.Y.Z 形式的正式 tag，不发预发布/修补标签。`);
    process.exit(1);
  }

  const { version, problems } = checkRelease({ root, expect });
  if (problems.length) {
    console.error("发版前置检查失败：");
    for (const problem of problems) console.error(`  - ${problem}`);
    process.exit(1);
  }
  console.log(`✅ 前置检查通过：${version}${expect ? `（tag ${expect}）` : ""}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2));
}
