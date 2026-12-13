#!/usr/bin/env node
/**
 * 发布说明门禁（check-release-notes.mjs）
 *
 * 为什么要有这个脚本（2026-12-13）：`release-notes.mjs` 在没有 CHANGELOG 时会把
 * `UPDATER_NOTES`（CI 里的 head_commit.message）直接塞进更新弹框。于是用户看到的
 * 「本次更新」是 `refactor: 两处刚越线的文件拉回 400 行以内` 这种句子——说的是
 * 我们改了哪段代码，不是用户会遇到什么。规则靠人记，总有一天会忘，所以改成机器闸：
 * 当前版本段没写、写得不合格，发版直接中止。
 *
 * ── 写作规范 ─────────────────────────────────────────────────────
 * 1. 说「你会遇到什么」，不说「我们改了哪段代码」。
 * 2. 说「以前怎样、现在怎样」，让用户能对上自己的经历。
 * 3. 每条写成 `- **用户会看到的变化**：一句话`，一条只说一件事。
 * 4. 标题是扫一眼就知道「我会不会碰到」的那层信息，≤24 字，不能是空壳词。
 * 5. 整条不超过 80 字。超了基本意味着塞了多件事，或在写技术论证。
 *
 * ── 用法 ─────────────────────────────────────────────────────────
 *   node scripts/check-release-notes.mjs                    # 校验 tauri.conf 里这一版
 *   node scripts/check-release-notes.mjs --stage=unreleased # 校验 Unreleased（pre-push 用）
 *   node scripts/check-release-notes.mjs --version 0.3.0    # 指定版本（测试用）
 *   node scripts/check-release-notes.mjs --file x.md        # 指定文件（测试用）
 *
 * 退出码：0 合规（或该段不存在且是 unreleased 阶段）/ 1 不合规。
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_FILE = path.join(root, "CHANGELOG.md");

/** 只认这几个分类。写别的名字会被拦下，避免内容被静默丢掉。 */
export const ITEM_SECTIONS = new Set(["新增", "变更", "修复", "优化", "安全", "改进"]);
const SUMMARY_SECTIONS = new Set(["更新摘要", "Highlights"]);

export const LIMITS = { title: 24, item: 80, summaryMin: 12, summaryMax: 160 };

/** 标题只写这些词 = 没写标题，读者扫一眼还是不知道发生了什么。 */
const HOLLOW_TITLES = new Set([
  "优化", "改进", "调整", "更新", "修复", "其他", "其它", "杂项", "若干", "变更", "改动", "问题",
]);

/** 一眼就知道是开发者术语的词。命中即拦，报错里给替换建议。 */
const HARD_TECH = [
  "tauri", "wry", "tao", "rust", "cargo", "clippy", "rustfmt", "vite", "vitest",
  "eslint", "tsc", "npm", "node", "webview", "json", "yaml", "toml", "sqlite",
  "axum", "api", "sdk", "cli", "http", "https", "refactor", "commit", "github actions",
  "主线程", "线程池", "阻塞", "异步", "轮询", "序列化", "反序列化", "编译", "内核",
  "钩子", "监听器", "注册表", "环境变量", "内存", "依赖注入", "缓存", "接口", "模块",
];

/** 代码痕迹：文件名、函数调用、反引号代码。 */
const CODE_TRACE = /`[^`]+`|\b[\w-]+\.(rs|tsx?|mjs|js|css|json|toml|sql)\b|\w+\(\)/;

/** 一看就是提交标题 / 占位 / 敷衍话。 */
const COMMIT_PREFIX = /^(feat|fix|chg|change|refactor|docs|chore|perf|sec|test|style|build|ci)(\([^)]*\))?\s*[:：]/i;
const PLACEHOLDERS = [
  /^v?\d+(\.\d+){1,3}\s*版本更新$/i,
  /版本更新$/,
  /^见\s*(git\s*)?提交历史$/i,
  /^(待补充|TODO|TBD|同上|略|若干)$/i,
  /(修复|优化|新增|调整|解决)[^\n]{0,4}若干/,
];

/** 条目形状：`- **用户会看到的变化**：一句话`。只认形状，长度另判才能给出准话。 */
const TITLED_ITEM = /^\*\*([^*]+)\*\*\s*[：:]\s*(\S[\s\S]*)$/;

/** 按字符数（不是 UTF-16 长度）数，中文与 emoji 都算一个。 */
export const width = (s) => [...s].length;

/** 剥掉 HTML 注释，避免示例文本被当成正文解析。 */
function stripComments(text) {
  return text.replace(/<!--[\s\S]*?-->/g, "");
}

/** 把 changelog 拆成 `## 标题` 段，段内再拆 `### 小节`。 */
export function splitSections(text) {
  const sections = [];
  let section = null;
  for (const [i, raw] of stripComments(text).split(/\r?\n/).entries()) {
    const h2 = /^##\s+(.+?)\s*$/.exec(raw);
    if (h2) {
      section = { heading: h2[1], line: i + 1, subs: [] };
      sections.push(section);
      continue;
    }
    const h3 = /^###\s+(.+?)\s*$/.exec(raw);
    if (h3 && section) {
      section.subs.push({ name: h3[1], line: i + 1, body: [] });
      continue;
    }
    if (section?.subs.length) {
      section.subs[section.subs.length - 1].body.push({ text: raw, line: i + 1 });
    }
  }
  return sections;
}

/** `## [0.2.2] - 2026-12-11` / `## v0.2.2` / `## [Unreleased]` → 归一键。 */
function sectionKey(heading) {
  const bracket = /\[([^\]]+)\]/.exec(heading);
  return (bracket ? bracket[1] : heading.split(/\s/)[0]).replace(/^v/i, "").trim();
}

/**
 * 取出某一版的原文（含 `###` 小节），给 release-notes.mjs 用。
 *
 * 为什么不让抽取脚本自己写一条正则：2026-12-13 实测 `^##\s*\[?v?0\.2\.2\]?`
 * 会把 `## [0.2.2-hold]`、甚至 `## [0.2.20]` 都当成 0.2.2，抽出来的说明虽然
 * 「成功」了，内容却是别的版本。判定只留一份，才不会一边严一边松。
 */
export function sectionRange(text, key) {
  const lines = stripComments(text).split(/\r?\n/);
  let from = -1;
  for (let i = 0; i < lines.length; i += 1) {
    const h2 = /^##\s+(.+?)\s*$/.exec(lines[i]);
    if (!h2) continue;
    if (from >= 0) return lines.slice(from, i).join("\n").trim() || null;
    if (sectionKey(h2[1]) === key) from = i + 1;
  }
  return from >= 0 ? lines.slice(from).join("\n").trim() || null : null;
}

function techHit(text) {
  const lower = text.toLowerCase();
  return HARD_TECH.find((word) => {
    const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    // 短词按词边界判，避免 "special" 命中 "ci"；中文词直接包含判。
    return /^[a-z]+$/.test(word)
      ? new RegExp(`(?<![a-z0-9])${escaped}(?![a-z0-9])`).test(lower)
      : lower.includes(word);
  });
}

/**
 * 校验一个 changelog 文本。
 *
 * 返回 `{ status, problems, summary, items }`：
 * - status = "ok" | "skipped"（unreleased 阶段没有该段）| "failed"
 * - problems 每条都带 `CHANGELOG.md:行号`，可直接贴进 CI 日志
 */
export function validateChangelog(text, { version, stage = "release", file = "CHANGELOG.md" } = {}) {
  const target = stage === "unreleased" ? "Unreleased" : version;
  if (!target) throw new Error("release 阶段必须给出 version");
  const where = (line) => `${file}:${line}`;
  const problems = [];

  const section = splitSections(text).find((s) => sectionKey(s.heading) === target);
  if (!section) {
    if (stage === "unreleased") {
      return { status: "skipped", problems, summary: "", items: 0, target };
    }
    return {
      status: "failed",
      problems: [`${where(1)} 找不到 [${target}] 段。发版前先在 CHANGELOG.md 写这一版的用户向说明。`],
      summary: "",
      items: 0,
      target,
    };
  }

  // 摘要：可有可无，但有就必须是一句话。
  let summary = "";
  let summaryLine = 0;
  for (const sub of section.subs) {
    if (!SUMMARY_SECTIONS.has(sub.name)) continue;
    summaryLine = sub.line;
    summary = sub.body.map((l) => l.text.trim()).filter(Boolean).join(" ");
    if (summary === "") {
      problems.push(`${where(sub.line)} 「${sub.name}」是空的：要么删掉这个小节，要么写一句话。`);
    }
  }
  if (summary) {
    const n = width(summary);
    if (n < LIMITS.summaryMin || n > LIMITS.summaryMax) {
      problems.push(
        `${where(summaryLine)} 摘要 ${n} 字，应在 ${LIMITS.summaryMin}~${LIMITS.summaryMax} 字之间（它会显示在更新弹框顶部）。`,
      );
    }
    const hit = techHit(summary) ?? (CODE_TRACE.test(summary) ? "代码痕迹" : null);
    if (hit) problems.push(`${where(summaryLine)} 摘要里出现「${hit}」，换成用户能看懂的说法。`);
  }

  let items = 0;
  for (const sub of section.subs) {
    if (SUMMARY_SECTIONS.has(sub.name)) continue;
    if (!ITEM_SECTIONS.has(sub.name)) {
      problems.push(
        `${where(sub.line)} 分类「${sub.name}」不在白名单：${[...ITEM_SECTIONS].join(" / ")}。`,
      );
      continue;
    }
    const bullets = sub.body.filter((l) => /^\s*[-*]\s+/.test(l.text));
    if (bullets.length === 0) {
      problems.push(`${where(sub.line)} 「${sub.name}」下面没有条目：空小节会让用户以为这版没改这块。`);
    }
    for (const { text: raw, line } of bullets) {
      items += 1;
      const body = raw.trim().replace(/^[-*]\s+/, "");
      const match = TITLED_ITEM.exec(body);
      if (!match) {
        // 提交标题最常犯这个错：直接 `- feat: 修好了`。分开给提示，比一句泛泛的
        // 「形状不对」有用。
        const hint = COMMIT_PREFIX.test(body)
          ? "看着像提交标题（feat: / fix: 开头），换成用户视角的说法。"
          : "要写成「- **标题**：一句话」，读者扫一眼才知道重点。";
        problems.push(`${where(line)} 条目形状不对：「${body.slice(0, 30)}」。${hint}`);
        continue;
      }
      const [, title, rest] = match;
      const t = title.trim();
      if (width(t) > LIMITS.title) {
        problems.push(`${where(line)} 标题「${t}」${width(t)} 字，超过 ${LIMITS.title} 字，会变成第二句正文。`);
      }
      if (HOLLOW_TITLES.has(t)) {
        problems.push(`${where(line)} 标题「${t}」是空壳词，换成用户能对上自己经历的那句话。`);
      }
      const total = width(t) + 1 + width(rest.replace(/\s+/g, " ").trim());
      if (total > LIMITS.item) {
        problems.push(`${where(line)} 整条 ${total} 字，超过 ${LIMITS.item} 字——多半塞了不止一件事。`);
      }
      const hit = techHit(body) ?? (CODE_TRACE.test(body) ? "代码痕迹" : null);
      if (hit) problems.push(`${where(line)} 出现「${hit}」，用户不需要知道这个。`);
      for (const re of PLACEHOLDERS) {
        if (re.test(body)) {
          problems.push(`${where(line)} 是占位或敷衍话：「${body.slice(0, 30)}」。`);
          break;
        }
      }
    }
    // 小节里除条目外的散文字：容易被当成正文吞掉，直接拦。
    for (const { text: raw, line } of sub.body) {
      const t = raw.trim();
      if (!t || /^\s*[-*]\s+/.test(raw)) continue;
      problems.push(`${where(line)} 这行不在任何条目前面：「${t.slice(0, 30)}」。每条都要以「- **标题**：」开头。`);
    }
  }

  if (items === 0 && problems.length === 0) {
    problems.push(`${where(section.line)} [${target}] 里没有任何条目。`);
  }

  return { status: problems.length ? "failed" : "ok", problems, summary, items, target };
}

function main(argv) {
  const arg = (name, fallback) => {
    const hit = argv.find((a) => a.startsWith(`--${name}=`));
    if (hit) return hit.slice(name.length + 3);
    const idx = argv.indexOf(`--${name}`);
    return idx >= 0 ? argv[idx + 1] : fallback;
  };

  const stage = arg("stage", "release");
  const file = path.resolve(arg("file", DEFAULT_FILE));
  const version =
    arg("version", null) ??
    JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8")).version;

  if (!fs.existsSync(file)) {
    console.error(`❌ 找不到 ${file}。发版需要用户向说明，不能空着。`);
    process.exit(1);
  }

  const result = validateChangelog(fs.readFileSync(file, "utf8"), {
    version,
    stage,
    file: path.basename(file),
  });

  if (result.status === "skipped") {
    console.log(`⏭  CHANGELOG 里没有 [Unreleased] 段，跳过（开发期允许）。`);
    return;
  }
  if (result.status === "failed") {
    console.error(`❌ CHANGELOG [${result.target}] 有 ${result.problems.length} 处不合规：\n`);
    for (const p of result.problems) console.error(`  ${p}`);
    console.error("\n写法见 CHANGELOG.md 顶部注释；改完再发版。");
    process.exit(1);
  }
  console.log(
    `✅ CHANGELOG [${result.target}]：${result.items} 条，摘要 ${width(result.summary)} 字。`,
  );
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main(process.argv.slice(2));
