#!/usr/bin/env node
/**
 * 抽取本次发布的用户向更新说明，写入 `dist/update-notes.txt`。
 *
 * 唯一来源是 `CHANGELOG.md` 里当前版本的小节（`### 更新摘要` + 分类条目），
 * 格式由 `check-release-notes.mjs` 把关。**不退回 commit message**：
 * 以前拿 `head_commit.message` 兜底，更新弹框里就会出现
 * 「refactor: 两处刚越线的文件拉回 400 行以内」——用户看不懂，也不该看到。
 *
 * 没有 CHANGELOG 段就直接失败。发版卡住一分钟，好过让用户读一年开发日志。
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { sectionRange } from "./check-release-notes.mjs";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const conf = JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const version = conf.version;

// 分段判定复用门禁脚本的同一份实现：两边各写一条正则，迟早一边严一边松。
// （实测过：`## [0.2.2-hold]` 会被前缀正则当成 0.2.2。）
function readChangelogSection() {
  const file = path.join(root, "CHANGELOG.md");
  if (!fs.existsSync(file)) return null;
  return sectionRange(fs.readFileSync(file, "utf8"), version);
}

const notes = readChangelogSection();
if (!notes) {
  console.error(
    `❌ CHANGELOG.md 里没有 [${version}] 这一版。\n` +
      `   先按「### 更新摘要 + - **标题**：一句话」写好，再跑 node scripts/check-release-notes.mjs 自检。`,
  );
  process.exit(1);
}

const out = path.join(root, "dist", "update-notes.txt");
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, `${notes}\n`, "utf8");
console.log(`✅ 已生成 ${path.relative(root, out)}（${notes.length} 字，来源：CHANGELOG）`);
