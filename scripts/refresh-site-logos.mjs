#!/usr/bin/env node
/**
 * 站点官方标识的刷新与校验。
 *
 * 为什么清单要进版本库：图标是第三方站点的官方标，来源与抓取日期必须可追溯。
 * 没有校验时，换了一张图没人知道它从哪来，也无法发现文件被误改。
 *
 * 用法：
 *   node scripts/refresh-site-logos.mjs --check   # 离线校验 sha256 与文件存在（pre-push 可用）
 *   node scripts/refresh-site-logos.mjs           # 联网重新下载并写回 src/assets/sites/
 *
 * 只负责下载与校验，不自动入版本库；刷新后请人工确认新图仍是官方标识再提交。
 */
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const MANIFEST = join(ROOT, "scripts", "site-logos.json");
const ASSET_DIR = join(ROOT, "src", "assets", "sites");

export const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** 校验清单与磁盘文件的哈希是否一致。返回问题列表，空数组表示通过。 */
export function checkLogos(manifest, readFile) {
  const problems = [];
  for (const entry of manifest.logos) {
    const path = `src/assets/sites/${entry.file}`;
    if (!readFile(path)) {
      problems.push(`${path} 不存在（来源 ${entry.source}）`);
      continue;
    }
    const digest = sha256(readFile(path));
    if (digest !== entry.sha256) {
      problems.push(`${path} 哈希不一致：清单 ${entry.sha256.slice(0, 12)}…，实际 ${digest.slice(0, 12)}…`);
    }
    if (!/^https:\/\//.test(entry.source)) problems.push(`${entry.file} 的来源不是 https 地址`);
    if (!/^\d{4}-\d{2}-\d{2}$/.test(entry.captured)) problems.push(`${entry.file} 缺少抓取日期`);
  }
  return problems;
}

async function download(url) {
  const response = await fetch(url, {
    redirect: "follow",
    headers: { "User-Agent": "Mozilla/5.0 (TimerBox logo refresh)" },
  });
  if (!response.ok) throw new Error(`HTTP ${response.status} ${url}`);
  return Buffer.from(await response.arrayBuffer());
}

async function refresh() {
  const manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
  for (const entry of manifest.logos) {
    const bytes = await download(entry.source);
    const next = sha256(bytes);
    writeFileSync(join(ASSET_DIR, entry.file), bytes);
    const changed = next === entry.sha256 ? "未变化" : `已更新 ${entry.sha256.slice(0, 12)}… → ${next.slice(0, 12)}…`;
    entry.sha256 = next;
    console.log(`${entry.file}: ${bytes.length} 字节，${changed}`);
  }
  writeFileSync(MANIFEST, JSON.stringify(manifest, null, 2) + "\n");
  console.log("已更新 scripts/site-logos.json，请检查图片后提交。");
}

async function main() {
  const manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
  if (process.argv.includes("--check")) {
    const problems = checkLogos(manifest, (path) => {
      const full = join(ROOT, ...path.split("/"));
      return existsSync(full) ? readFileSync(full) : null;
    });
    if (problems.length) {
      console.error(`❌ 站点标识校验失败（${problems.length} 处）：\n  ` + problems.join("\n  "));
      process.exit(1);
    }
    console.log(`✅ 站点标识 ${manifest.logos.length} 个，来源与哈希一致。`);
    return;
  }
  await refresh();
}

const isEntry = process.argv[1] && fileURLToPath(import.meta.url) === join(process.argv[1]);
if (isEntry) {
  await main();
}
