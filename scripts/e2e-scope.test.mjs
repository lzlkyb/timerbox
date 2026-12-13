import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { isUnrelated, shouldRun, changedFiles } from "./e2e-scope.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("文档与设计稿不影响签到运行时", () => {
  for (const f of [
    "README.md",
    "CHANGELOG.md",
    "docs/release-flow.md",
    "design-prototype/mock.html",
    "LICENSE",
  ]) {
    assert.equal(isUnrelated(f), true, f);
  }
});

test("前端整棵树都不影响 Rust 侧端到端", () => {
  for (const f of [
    "src/App.tsx",
    "src/styles/base.css",
    "src/checkin/CheckinPanel.tsx",
    "index.html",
    "vite.config.ts",
  ]) {
    assert.equal(isUnrelated(f), true, f);
  }
});

test("签到运行时与 CI 自身必须跑", () => {
  for (const f of [
    "src-tauri/src/checkin/adapter/login.rs",
    "src-tauri/src/checkin/mock_site/pages.rs",
    "src-tauri/Cargo.toml",
    "scripts/run-e2e.mjs",
    "scripts/e2e-scope.mjs",
    ".github/workflows/build.yml",
    "package.json",
    "rust-toolchain.toml",
  ]) {
    assert.equal(isUnrelated(f), false, f);
  }
});

test("只要有一个文件相关就要跑", () => {
  const v = shouldRun(["README.md", "src/App.tsx", "src-tauri/src/lib.rs"]);
  assert.equal(v.run, true);
  assert.deepEqual(v.relevant, ["src-tauri/src/lib.rs"]);
});

test("全是无关文件才跳过", () => {
  const v = shouldRun(["docs/a.md", "src/App.tsx", "public/icon.svg"]);
  assert.equal(v.run, false);
  assert.deepEqual(v.relevant, []);
});

test("空改动不跑（空提交没有可验的东西）", () => {
  const v = shouldRun([]);
  assert.equal(v.run, false);
});

test("Windows 反斜杠与 ./ 前缀都能归一", () => {
  assert.equal(isUnrelated(".\\docs\\a.md"), true);
  assert.equal(isUnrelated("./src/App.tsx"), true);
  assert.equal(isUnrelated("src-tauri\\src\\lib.rs"), false);
});

test("拿不到 base 时返回 null（调用方据此默认跑）", () => {
  assert.equal(changedFiles(undefined, "HEAD"), null);
  assert.equal(changedFiles("", "HEAD"), null);
  // 全零 sha：新建分支的 push，没有可比较的基线
  assert.equal(changedFiles("0000000000000000000000000000000000000000", "HEAD"), null);
});

test("工作流里跳过条件必须默认跑（不等于 false），不能写成等于 true", () => {
  // 2026-12-13 的真实事故：outputs 声明漏提交 → needs.e2e-scope.outputs.run
  // 恒为空串 → `== 'true'` 恒假 → 端到端被静默跳过、CI 全绿。
  // 极性反过来（`!= 'false'`）时空串落到「跑」，最坏只是白跑两分钟。
  const workflow = readFileSync(
    path.join(root, ".github", "workflows", "build.yml"),
    "utf8",
  );
  assert.equal(
    /needs\.e2e-scope\.outputs\.run\s*==\s*'true'/.test(workflow),
    false,
    "不能用 `== 'true'`：输出为空时它会静默跳过门禁",
  );
  assert.ok(
    /needs\.e2e-scope\.outputs\.run\s*!=\s*'false'/.test(workflow),
    "至少要有一处 `!= 'false'` 的默认跑条件",
  );
  // 跳过那一步必须显式判 false，否则「跳过提示」会跟着默认跑一起亮
  assert.ok(
    /needs\.e2e-scope\.outputs\.run\s*==\s*'false'/.test(workflow),
    "跳过提示那一步应当判 `== 'false'`",
  );
});
