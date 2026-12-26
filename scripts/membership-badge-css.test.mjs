import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { JSDOM } from "jsdom";

// 窄窗降级、720px 一档收紧与折叠区只存在于 CSS：jsdom 不计算媒体查询，
// 这里直接读真实源码断言，避免样式被改回或只存在于设计稿里。
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const badgeCss = readFileSync(path.join(root, "src/App/views/tier-badge.css"), "utf8");
const membershipCss = readFileSync(path.join(root, "src/App/views/membership.css"), "utf8");
const membershipCenterCss = readFileSync(path.join(root, "src/App/views/membership-center.css"), "utf8");

test("会员与邀请横幅仅在悬浮玥玥有安全落点时用表针代替人物", () => {
  const { window } = new JSDOM(
    '<style>' + membershipCenterCss + '</style><main class="shell-main">' +
    '<section id="view-membership"><div class="ma-art"><svg><g class="ma-hands" /></svg><img></div></section>' +
    '<div class="pet-dock"><button class="pet-stage"></button></div></main>',
  );
  const visible = selector => window.getComputedStyle(window.document.querySelector(selector)).display !== "none";
  const stage = window.document.querySelector(".pet-stage");
  assert.deepEqual([visible("img"), visible(".ma-hands")], [false, true]);
  stage.dataset.noSpace = "true";
  assert.deepEqual([visible("img"), visible(".ma-hands")], [true, false]);
  delete stage.dataset.noSpace;
  stage.parentElement.remove();
  assert.deepEqual([visible("img"), visible(".ma-hands")], [true, false]);
  window.close();
});

function mediaBlock(css, width) {
  const start = css.indexOf(`@media (max-width: ${width}px) {`);
  assert.ok(start >= 0, `缺少 @media (max-width: ${width}px)`);
  let depth = 0;
  for (let i = css.indexOf("{", start); i < css.length; i += 1) {
    if (css[i] === "{") depth += 1;
    else if (css[i] === "}") {
      depth -= 1;
      if (depth === 0) return css.slice(start, i + 1);
    }
  }
  throw new Error("媒体查询块未闭合");
}

test("窄窗 < 980px：独立徽章按钮收起，云端按钮里换成档位短名", () => {
  const block = mediaBlock(badgeCss, 979);
  assert.match(block, /\.cloud-entry \.cloud-entry-label \{ display: none; \}/);
  assert.match(block, /\.cloud-entry \.cloud-entry-short \{ display: inline;/);
  assert.match(block, /\.cloud-tier-entry \{ display: none; \}/);
  // 短名默认隐藏（宽窗由独立徽章按钮承担），避免宽窗同时出现「云端 Plus」和徽章
  assert.match(badgeCss, /\.cloud-entry-short \{ display: none; \}/);
});

test("720px 一档：导航与云端入口各收 1px 横向内边距、短名字号 11px", () => {
  const block = mediaBlock(badgeCss, 760);
  assert.match(block, /\.workspace-nav button \{ padding: 0 6px; gap: 4px; \}/);
  assert.match(block, /\.cloud-entry \{ padding: 4px 6px; \}/);
  assert.match(block, /\.cloud-entry-short \{ font-size: 11px; \}/);
});

test("会员卡权益详情折叠与套餐差异样式存在", () => {
  assert.match(membershipCss, /\.membership-details > summary \{/);
  assert.match(membershipCss, /\.membership-plan-delta \{/);
  assert.match(membershipCss, /\.membership-qr-zoom \{/);
  assert.match(membershipCss, /\.membership-section-anchor \{/);
});

test("云端中心只读摘要卡与历史档只读说明样式存在", () => {
  assert.match(membershipCss, /\.membership-summary \.membership-card-main \{/);
  assert.match(membershipCss, /\.membership-summary-note \{/);
  assert.match(membershipCss, /\.membership-legacy-note \{/);
  assert.match(membershipCss, /\.membership-metric strong\.is-warn \{/);
});

function blockAfter(css, header) {
  const start = css.indexOf(header);
  assert.ok(start >= 0, `缺少 ${header}`);
  let depth = 0;
  for (let i = css.indexOf("{", start); i < css.length; i += 1) {
    if (css[i] === "{") depth += 1;
    else if (css[i] === "}") {
      depth -= 1;
      if (depth === 0) return css.slice(start, i + 1);
    }
  }
  throw new Error(`${header} 未闭合`);
}

test("首购原价划线在套餐卡与摘要条都有样式，窄窗与矮窗收紧字号", () => {
  assert.match(membershipCenterCss, /\.ma-price \{/);
  // 档位名样式不能命中价格块，否则价格块会被撑成 16px/居中/5px 间距
  assert.match(membershipCenterCss, /\.ma-levels > span:not\(\.ma-price\) \{/);
  assert.match(
    membershipCenterCss,
    /\.ma-price del,\s*\.ma-summary del \{[^}]*color: var\(--muted\);[^}]*text-decoration: line-through;/,
  );
  assert.match(
    blockAfter(membershipCenterCss, "@container member (max-width:670px) {"),
    /\.ma-price del,\s*\.ma-summary del \{[^}]*font-size: 11px;/,
  );
  assert.match(
    blockAfter(membershipCenterCss, "@media (max-height: 730px) {"),
    /\.ma-price del,\s*\.ma-summary del \{[^}]*font-size: 11px;/,
  );
});

test("云端 AI 次数标签在档位卡有样式，窄窗与矮窗收紧字号且不换行", () => {
  assert.match(
    membershipCenterCss,
    /\.ma-ai \{[^}]*display: inline-flex;[^}]*white-space: nowrap;/,
  );
  assert.match(
    blockAfter(membershipCenterCss, "@container member (max-width:670px) {"),
    /\.ma-ai \{[^}]*font-size: 10px;/,
  );
  assert.match(
    blockAfter(membershipCenterCss, "@media (max-height: 730px) {"),
    /\.ma-ai \{[^}]*font-size: 10px;/,
  );
});
