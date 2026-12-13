import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildPolicy } from "./generate-update-policy.mjs";
import { validateArtifacts } from "./verify-update-artifacts.mjs";
import { validateChangelog, sectionRange } from "./check-release-notes.mjs";

const now = new Date("2026-12-11T00:00:00Z");
test("默认非强制，显式强制才开启；拒绝最低版本超过 latest", () => {
  assert.equal(buildPolicy({ version: "0.3.0", now }).enforced, false);
  assert.equal(buildPolicy({ version: "0.3.0", policy: { enforced: true }, now }).enforced, true);
  assert.throws(() => buildPolicy({ version: "0.3.0", policy: { minSupportedVersion: "0.4.0" }, now }), /高于/);
  assert.throws(() => buildPolicy({ version: "0.3.0", policy: { graceDays: -1 }, now }), /负/);
});

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "timerbox-release-test-"));
  const write = (name, value) => {
    const file = path.join(root, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, typeof value === "string" ? value : JSON.stringify(value));
  };
  const signature = "signed-installer";
  const manifest = { version: "0.3.0", platforms: { "windows-x86_64": {
    signature, url: "https://github.com/lzlkyb/timerbox/releases/download/v0.3.0/TimerBox.exe",
  } } };
  write("src-tauri/tauri.conf.json", { version: "0.3.0" });
  write("dist/updater.json", manifest);
  write("dist/updater-gitee.json", { ...manifest, platforms: { "windows-x86_64": {
    signature, url: "https://gitee.com/lzul/timerbox/releases/download/v0.3.0/TimerBox.exe",
  } } });
  write("src-tauri/target/release/bundle/nsis/TimerBox.exe", "installer");
  write("src-tauri/target/release/bundle/nsis/TimerBox.exe.sig", signature);
  write("dist/update-policy.json", buildPolicy({ version: "0.3.0", now }));
  write("dist/update-policy.json.sig", "signed-policy");
  return { root, write, manifest };
}

test("完整产物放行；空签名、签名错配、缺少镜像或安装包、错误 URL 必须拒绝", () => {
  const f = fixture();
  try {
    assert.deepEqual(validateArtifacts(f.root), []);
    f.write("src-tauri/target/release/bundle/nsis/TimerBox.exe.sig", "");
    assert.ok(validateArtifacts(f.root).some((p) => p.includes("内容为空")));
    f.write("src-tauri/target/release/bundle/nsis/TimerBox.exe.sig", "other-signature");
    assert.ok(validateArtifacts(f.root).some((p) => p.includes("签名不一致")));
    f.write("src-tauri/target/release/bundle/nsis/TimerBox.exe.sig", "signed-installer");
    f.write("src-tauri/target/release/bundle/nsis/TimerBox.exe", "");
    assert.ok(validateArtifacts(f.root).some((p) => p.includes("非空安装包")));
    f.write("src-tauri/target/release/bundle/nsis/TimerBox.exe", "installer");
    f.write("dist/updater-gitee.json", {});
    assert.ok(
      validateArtifacts(f.root, { require: ["windows-x86_64"] }).some((p) =>
        p.includes("缺少 windows-x86_64"),
      ),
    );
    f.manifest.platforms["windows-x86_64"].url = "not-url";
    f.write("dist/updater.json", f.manifest);
    assert.ok(validateArtifacts(f.root).some((p) => p.includes("URL 非法")));
  } finally { fs.rmSync(f.root, { recursive: true, force: true }); }
});

// ── 发布说明门禁 ──────────────────────────────────────────────────
// 这些用例的作用不是「覆盖代码」，是把 2026-12-13 那次事故钉住：没有 CHANGELOG 时
// CI 拿 head_commit.message 当用户文案，更新弹框里出现了「refactor: 两处刚越线的
// 文件拉回 400 行以内」。闸松一寸，这种句子就会回到用户眼前。

const changelog = (body) => `# 更新日志\n\n## [0.3.0] - 2026-12-20\n\n${body}\n`;
const check = (text, opts = {}) => validateChangelog(text, { version: "0.3.0", ...opts });

const GOOD = changelog(`### 更新摘要
现在电脑关着也能按时跑任务，跑完的结果会记在列表里。

### 新增

- **任务可以交给云端执行**：打开开关后，电脑关着也会按时间表跑。`);

test("合规的版本段放行，并数清条目", () => {
  const r = check(GOOD);
  assert.equal(r.status, "ok", r.problems.join("\n"));
  assert.equal(r.items, 1);
});

test("缺当前版本段直接失败；Unreleased 缺失只跳过", () => {
  const r = check(GOOD, { version: "0.4.0" });
  assert.equal(r.status, "failed");
  assert.match(r.problems.join("\n"), /找不到 \[0\.4\.0\]/);

  // 开发期允许还没有 Unreleased 段，否则刚开分支就被钩子卡住。
  assert.equal(check(GOOD, { stage: "unreleased" }).status, "skipped");
});

test("标题过长、空壳标题、整条超长都要拦", () => {
  const tooLong = changelog(`### 新增

- **把超过二十四个字的标题写成一整句话就会变成第二句正文**：现在不会了。`);
  assert.match(check(tooLong).problems.join("\n"), /超过 24 字/);

  const hollow = changelog(`### 新增

- **优化**：现在打开更快了。`);
  assert.match(check(hollow).problems.join("\n"), /空壳词/);

  const longItem = changelog(`### 新增

- **下载更快**：${"以前要等很久现在不用了".repeat(7)}`);
  assert.match(check(longItem).problems.join("\n"), /整条 \d+ 字/);
});

test("技术词与代码痕迹按用户视角拦下", () => {
  const tech = changelog(`### 修复

- **启动更稳了**：以前编译失败就会打不开。`);
  assert.match(check(tech).problems.join("\n"), /出现「编译」/);

  const trace = changelog(`### 修复

- **启动更稳了**：改了 \`main.rs\` 之后不再闪退。`);
  assert.match(check(trace).problems.join("\n"), /代码痕迹/);
});

test("分类白名单、条目形状、摘要长度都要把关", () => {
  const wrongCat = changelog(`### 乱七八糟

- **顺手修好了**：现在不闪了。`);
  assert.match(check(wrongCat).problems.join("\n"), /不在白名单/);

  // 提交标题直接抄进来，是最常见的退路，要给出专门提示而不是泛泛的形状错误。
  const commitTitle = changelog(`### 修复

- feat: 顺手修好了`);
  assert.match(check(commitTitle).problems.join("\n"), /看着像提交标题/);

  const shortSummary = changelog(`### 更新摘要
好了。

### 修复

- **顺手修好了**：现在不闪了。`);
  assert.match(check(shortSummary).problems.join("\n"), /摘要 3 字/);
});

test("分类下没有条目也要拦", () => {
  const emptyCat = changelog(`### 修复
`);
  assert.match(check(emptyCat).problems.join("\n"), /没有条目/);
});

test("版本段判定不做前缀匹配：0.2.2-hold 与 0.2.20 都不算 0.2.2", () => {
  // 旧抽取正则 `\[?v?0\.2\.2\]?` 会把这两个都当成 0.2.2，于是更新弹框里
  // 显示的是别的版本的内容，而且一路「成功」不报错。
  const similar = `# 更新日志\n\n## [0.2.2-hold]\n\n- **别的版本**：不该被抽走。\n\n## [0.2.20]\n\n- **更后面的版本**：也不该被抽走。\n`;
  assert.equal(sectionRange(similar, "0.2.2"), null);

  const exact = `# 更新日志\n\n## [0.2.2] - 2026-12-11\n\n- **这一版**：只能抽这一段。\n\n## [0.2.3]\n\n- **下一版**：不关这一版的事。\n`;
  const got = sectionRange(exact, "0.2.2");
  assert.match(got, /这一版/);
  assert.doesNotMatch(got, /下一版/);
  assert.doesNotMatch(got, /0\.2\.3/);
});

test("仓库自带的 CHANGELOG 当前版本段必须合规", () => {
  const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
  const version = JSON.parse(
    fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8"),
  ).version;
  const text = fs.readFileSync(path.join(root, "CHANGELOG.md"), "utf8");
  const r = validateChangelog(text, { version, file: "CHANGELOG.md" });
  assert.equal(r.status, "ok", r.problems.join("\n"));
});
