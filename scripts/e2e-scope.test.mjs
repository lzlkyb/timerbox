import assert from "node:assert/strict";
import test from "node:test";
import { isUnrelated, shouldRun, changedFiles } from "./e2e-scope.mjs";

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
