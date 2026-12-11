#!/usr/bin/env node
/**
 * 生成并签名强制更新策略 `update-policy.json`。
 *
 * ## 为什么单独一份文件
 *
 * `updater.json` 的 schema 属于 tauri-plugin-updater，往里塞自定义字段等于把兼容性
 * 赌在第三方实现上。策略独立后，改「是否强制」不需要重新打包安装包，只要换一份
 * 几 KB 的文件。
 *
 * ## 默认不强制
 *
 * `release-policy.json` 缺失、解析失败或没有 `enforced: true` 时，一律输出
 * `enforced: false`。发版脚本每次都重新生成，所以「上次强制过、这次忘了关」不会
 * 靠人记 —— 默认值由脚本保证。
 *
 * ## 签名覆盖的内容
 *
 * 客户端验的是 `POLICY_PREFIX + JSON 正文`，不是单独的 JSON 文件。签名与正文必须
 * 一一对应；任何一方改了格式都会在客户端 fail-open（不强制），不会把用户锁死。
 *
 * 用法：
 *   node scripts/generate-update-policy.mjs           # 生成 + 签名（CI 用）
 *   node scripts/generate-update-policy.mjs --check   # 只校验，不签名（本地/门禁用）
 */
import fs from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const confPath = path.join(root, "src-tauri", "tauri.conf.json");
const policyPath = path.join(root, "release-policy.json");
const outPath = process.env.POLICY_OUTPUT || path.join(root, "dist", "update-policy.json");

export const SCHEMA = 1;
export const POLICY_PREFIX = "TimerBox update policy v1\n";
export const DEFAULT_GRACE_DAYS = 1;
const DAY_MS = 24 * 60 * 60 * 1000;

/** `x.y.z` / `vX.Y.Z` → [major, minor, patch]；其余返回 null。 */
export function parseVersion(raw) {
  if (typeof raw !== "string") return null;
  const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(raw.trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

export function compareVersions(a, b) {
  const left = parseVersion(a);
  const right = parseVersion(b);
  if (!left || !right) return null;
  return left[0] - right[0] || left[1] - right[1] || left[2] - right[2];
}

/**
 * 纯函数：生成策略对象。所有边界校验都放在这里，方便直接单测。
 *
 * @param {{version: string, policy?: object, now?: Date}} args
 */
export function buildPolicy({ version, policy = {}, now = new Date() }) {
  const latestVersion = version;
  const minSupportedVersion = policy.minSupportedVersion || latestVersion;
  const enforced = policy.enforced === true;

  if (!parseVersion(latestVersion)) {
    throw new Error(`版本号不合法: ${latestVersion}`);
  }
  if (!parseVersion(minSupportedVersion)) {
    throw new Error(`minSupportedVersion 不合法: ${minSupportedVersion}（只接受 x.y.z）`);
  }
  if (compareVersions(minSupportedVersion, latestVersion) > 0) {
    throw new Error(
      `minSupportedVersion (${minSupportedVersion}) 高于本次版本 (${latestVersion})：` +
        "这会把用户锁死在「升到最新也不满足」的状态，拒绝生成策略。",
    );
  }

  const graceDays = Number.isFinite(policy.graceDays) ? policy.graceDays : DEFAULT_GRACE_DAYS;
  if (graceDays < 0) throw new Error(`graceDays 不能为负: ${graceDays}`);
  if (enforced && !String(policy.message || "").trim()) {
    console.warn("[WARN] 强制更新没有 message，将使用默认说明");
  }

  const graceUntil = new Date(now.getTime() + graceDays * DAY_MS);
  return {
    schema: SCHEMA,
    latestVersion,
    minSupportedVersion,
    enforced,
    graceUntil: graceUntil.toISOString(),
    message:
      String(policy.message || "").trim() || `请升级到 v${minSupportedVersion} 后继续使用。`,
    updatedAt: now.toISOString(),
    expiresAt: new Date(graceUntil.getTime() + 7 * DAY_MS).toISOString(),
  };
}

export function signedPayload(policy) {
  return POLICY_PREFIX + JSON.stringify(policy);
}

/** 用 Tauri CLI 的 minisign 私钥签名。输出是 ASCII 的 `.sig` 文本。 */
function signPayload(payload) {
  const dir = fs.mkdtempSync(path.join(tmpdir(), "timerbox-update-policy-"));
  const input = path.join(dir, "policy.txt");
  const signature = `${input}.sig`;
  try {
    fs.writeFileSync(input, payload, "utf8");
    const cli = path.join(root, "node_modules", "@tauri-apps", "cli", "tauri.js");
    execFileSync(process.execPath, [cli, "signer", "sign", input], {
      cwd: root,
      stdio: "pipe",
      env: process.env,
    });
    const sig = fs.readFileSync(signature, "utf8").trim();
    if (!sig) throw new Error("签名为空");
    return sig;
  } catch (error) {
    throw new Error(`无法签署更新策略，请检查 TAURI_SIGNING_PRIVATE_KEY：${error.message}`);
  } finally {
    fs.rmSync(signature, { force: true });
    fs.rmSync(input, { force: true });
    fs.rmSync(dir, { force: true, recursive: true });
  }
}

function fail(message) {
  console.error(`❌ ${message}`);
  process.exit(1);
}

function main() {
  if (!fs.existsSync(confPath)) fail(`找不到 ${confPath}`);
  const conf = JSON.parse(fs.readFileSync(confPath, "utf8"));
  if (!conf.version) fail("tauri.conf.json 缺少 version 字段");

  let policy = {};
  if (fs.existsSync(policyPath)) {
    try {
      policy = JSON.parse(fs.readFileSync(policyPath, "utf8"));
    } catch (error) {
      fail(`release-policy.json 解析失败: ${error.message}`);
    }
  } else {
    console.log("未找到 release-policy.json，按「不强制更新」生成");
  }

  const checkOnly = process.argv.includes("--check");
  let result;
  try {
    result = buildPolicy({ version: conf.version, policy });
  } catch (error) {
    fail(error.message);
  }

  if (checkOnly) {
    console.log("✅ 策略校验通过（未签名）");
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  // 必须先决定写入文件的字节，再签同一串字节。签名覆盖的是「前缀 + 文件正文」，
  // 如果先签 compact JSON、再写 pretty JSON，客户端验签必然失败。
  const body = `${JSON.stringify(result, null, 2)}\n`;
  let signature;
  try {
    signature = signPayload(POLICY_PREFIX + body);
  } catch (error) {
    fail(error.message);
  }

  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, body, "utf8");
  fs.writeFileSync(`${outPath}.sig`, `${signature}\n`, "utf8");
  console.log(
    `✅ 已生成 ${path.relative(root, outPath)}：enforced=${result.enforced} ` +
      `min=${result.minSupportedVersion} latest=${result.latestVersion} ` +
      `graceUntil=${result.graceUntil}`,
  );
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
