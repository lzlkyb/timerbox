#!/usr/bin/env node
/**
 * 抽取本次发布的用户向更新说明，写入 `dist/update-notes.txt`。
 *
 * 优先级：
 *   1. `CHANGELOG.md` 中当前版本的小节（含 `### 更新摘要` / 分类条目）
 *   2. 环境变量 `UPDATER_NOTES`（CI 里的 commit message）
 *   3. 只写版本号，保证清单里不为空
 *
 * 不把 commit message 直接当最终文案：commit 里常带函数名、文件名、CI 操作说明，
 * 用户不需要看这些。有 CHANGELOG 时用它，没有时才退回 commit。
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const conf = JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const version = conf.version;

function readChangelogSection() {
  const file = path.join(root, "CHANGELOG.md");
  if (!fs.existsSync(file)) return null;
  const text = fs.readFileSync(file, "utf8");
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const heading = new RegExp(`^##\\s*\\[?v?${escaped}\\]?[^\\n]*$`, "m");
  const match = heading.exec(text);
  if (!match) return null;
  const start = match.index + match[0].length;
  const rest = text.slice(start);
  const next = rest.search(/^##\s/m);
  const section = (next >= 0 ? rest.slice(0, next) : rest).trim();
  return section || null;
}

const section = readChangelogSection();
const fallback = (process.env.UPDATER_NOTES || "").trim();
const notes = section || fallback || `TimerBox v${version} 已发布`;

const out = path.join(root, "dist", "update-notes.txt");
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, `${notes}\n`, "utf8");
console.log(`✅ 已生成 ${path.relative(root, out)}（${notes.length} 字，来源：${section ? "CHANGELOG" : fallback ? "commit" : "默认"}）`);
