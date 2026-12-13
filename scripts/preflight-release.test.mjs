/**
 * preflight-release.mjs 的门禁守卫。
 *
 * 这些断言是「发版前最后一道纯文件检查」，写错了不会红，只会静默放行 ——
 * 所以每条都要有正反两个用例：合格的过、不合格的必须被拦。
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { checkRelease } from "./preflight-release.mjs";

const CHANGELOG_OK = `# Changelog

## [0.2.2] - 2026-12-13

### 更新摘要
这一版让定时任务在断网后自动续上，不再需要手动重启一次。

### 修复
- **断网后任务不再卡住**：以前要干等超时，现在会自动重试并接着跑。
`;

function fixture({ version = "0.2.2", cargo, tauri, pkg, changelog = CHANGELOG_OK } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "timerbox-preflight-"));
  fs.mkdirSync(path.join(root, "src-tauri"), { recursive: true });
  fs.writeFileSync(
    path.join(root, "src-tauri", "Cargo.toml"),
    `[package]\nname = "timerbox"\nversion = "${cargo ?? version}"\n`,
  );
  fs.writeFileSync(
    path.join(root, "src-tauri", "tauri.conf.json"),
    JSON.stringify({
      productName: "TimerBox",
      version: tauri ?? version,
      bundle: { active: true },
    }),
  );
  fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ version: pkg ?? version }));
  fs.writeFileSync(path.join(root, "CHANGELOG.md"), changelog);
  return root;
}

test("三处版本一致、CHANGELOG 有合格段 → 通过", () => {
  const { problems, version } = checkRelease({ root: fixture(), expect: "v0.2.2" });
  assert.deepEqual(problems, []);
  assert.equal(version, "0.2.2");
});

test("tag 与版本号不一致 → 拦下", () => {
  const { problems } = checkRelease({ root: fixture(), expect: "v0.2.3" });
  assert.ok(problems.some((p) => p.includes("v0.2.3")), problems.join("\n"));
});

test("三处版本号不一致 → 拦下并列出差异", () => {
  const { problems } = checkRelease({
    root: fixture({ cargo: "0.2.2", tauri: "0.2.1", pkg: "0.2.2" }),
    expect: "v0.2.2",
  });
  assert.ok(problems.some((p) => p.includes("三处版本号不一致")), problems.join("\n"));
  assert.ok(problems.some((p) => p.includes("tauri.conf.json=0.2.1")), problems.join("\n"));
});

test("CHANGELOG 缺该版本段 → 拦下", () => {
  const { problems } = checkRelease({
    root: fixture({ changelog: "# Changelog\n\n## [0.2.1] - 2026-12-01\n\n### 修复\n- **旧版**：以前这样，现在那样。\n" }),
    expect: "v0.2.2",
  });
  assert.ok(problems.some((p) => p.includes("找不到 [0.2.2] 段")), problems.join("\n"));
});

test("CHANGELOG 段不合格（条目没有标题形状）→ 拦下", () => {
  const { problems } = checkRelease({
    root: fixture({
      changelog: `# Changelog

## [0.2.2] - 2026-12-13

### 更新摘要
这一版让定时任务在断网后自动续上，不再需要手动重启一次。

### 修复
- 修好了几个问题。
`,
    }),
    expect: "v0.2.2",
  });
  assert.ok(problems.some((p) => p.includes("条目形状不对")), problems.join("\n"));
});

test("不带 expect 时只校验三处一致（本地随手验）", () => {
  assert.deepEqual(checkRelease({ root: fixture() }).problems, []);
  assert.ok(
    checkRelease({ root: fixture({ tauri: "9.9.9" }) }).problems.some((p) =>
      p.includes("三处版本号不一致"),
    ),
  );
});
