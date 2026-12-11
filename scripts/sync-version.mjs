#!/usr/bin/env node
/**
 * 版本号同步：以 `src-tauri/Cargo.toml` 为唯一真源，写到 package.json 与 tauri.conf.json。
 *
 * ## 为什么需要
 *
 * 版本号现在有三处：Cargo.toml、package.json、tauri.conf.json。改一次要记得改三处，
 * 忘一处就会出现「安装包里显示 0.2.0、关于页显示 0.3.0」这种说不清的现象，而
 * `tauri build` 用的是 tauri.conf.json 那份 —— 打包版本号错了，自动更新就判断不准
 * （本地版本高会被当成「已是最新」，本地版本低会反复提示更新）。
 *
 * ## 为什么真源选 Cargo.toml
 *
 * 它是 `tauri build` 与 installer 实际读的那份，`Cargo.lock` 也会跟着它走。
 * 选 package.json 当源则会出现 Rust 侧与锁文件不同步。
 *
 * 用法：
 *   node scripts/sync-version.mjs          # 从 Cargo.toml 同步到其它两处
 *   node scripts/sync-version.mjs --check  # 只校验，不一致则退出码 1（给门禁用）
 */
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const checkOnly = process.argv.includes("--check");

const cargoPath = join(root, "src-tauri", "Cargo.toml");
const pkgPath = join(root, "package.json");
const tauriPath = join(root, "src-tauri", "tauri.conf.json");

/** 从 Cargo.toml 读 `[package] version`，不引 toml 依赖（只需这一行） */
function readCargoVersion() {
  const text = readFileSync(cargoPath, "utf8");
  // 只看 [package] 段，避免命中 [dependencies] 里某个依赖的 version =
  const pkgStart = text.indexOf("[package]");
  if (pkgStart < 0) throw new Error("Cargo.toml 里找不到 [package] 段");
  const nextSection = text.indexOf("\n[", pkgStart + 1);
  const section = text.slice(pkgStart, nextSection < 0 ? undefined : nextSection);
  const m = section.match(/^version\s*=\s*"([^"]+)"/m);
  if (!m) throw new Error("Cargo.toml 的 [package] 段里找不到 version");
  return m[1];
}

const version = readCargoVersion();
const mismatches = [];

// package.json：解析后改写，只动 version 字段，保留原有缩进风格
const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
if (pkg.version !== version) {
  mismatches.push({ file: "package.json", from: pkg.version, to: version });
  if (!checkOnly) {
    pkg.version = version;
    writeFileSync(pkgPath, `${JSON.stringify(pkg, null, 2)}\n`, "utf8");
  }
}

// tauri.conf.json：同样是 JSON，但用正则改写以避免整体重排（保留注释式空行与顺序）
const tauriText = readFileSync(tauriPath, "utf8");
const tauriVersion = JSON.parse(tauriText).version;
if (tauriVersion !== version) {
  mismatches.push({ file: "src-tauri/tauri.conf.json", from: tauriVersion, to: version });
  if (!checkOnly) {
    const next = tauriText.replace(
      /("version"\s*:\s*)"[^"]*"/,
      (_m, prefix) => `${prefix}"${version}"`,
    );
    writeFileSync(tauriPath, next, "utf8");
  }
}

if (mismatches.length === 0) {
  console.log(`✅ 版本号一致：${version}`);
  process.exit(0);
}

if (checkOnly) {
  console.error(`❌ 版本号不一致（真源 Cargo.toml = ${version}）：`);
  for (const m of mismatches) {
    console.error(`   ${m.file}: ${m.from} → 应为 ${m.to}`);
  }
  console.error("\n   运行 'node scripts/sync-version.mjs' 修复。");
  process.exit(1);
}

for (const m of mismatches) {
  console.log(`已同步 ${m.file}: ${m.from} → ${m.to}`);
}
console.log(`✅ 全部同步到 ${version}`);