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

// Gitee 上传 mac 包（11.6 MB）撞上 undici 默认 300 秒 headersTimeout，
// 0.2.3 实测 305 秒后 fetch failed。两个陷阱：
// 1. AbortSignal.timeout() 只能更早中止，延长不了 headersTimeout；
// 2. undici 不能静态 import —— publish job 只跑 node 脚本、从不 npm ci，
//    静态 import 会让它在 ERR_MODULE_NOT_FOUND 上直接死（0.2.3 第二次踩到）。
test("Gitee 上传放宽 headersTimeout：动态 import，且不靠 AbortSignal", async () => {
  const fs = await import("node:fs/promises");
  const source = await fs.readFile(new URL("./publish-gitee.mjs", import.meta.url), "utf8");

  // 动态 import，不能是顶部静态 import
  assert.ok(
    source.includes('await import("undici")'),
    "undici 必须动态 import：publish job 没有 node_modules",
  );
  assert.ok(
    !/^import\s[^;]*from\s+"undici"/m.test(source),
    "undici 不能静态 import，否则 publish job 直接 ERR_MODULE_NOT_FOUND",
  );

  // 真正起作用的是 dispatcher，不是 signal
  assert.ok(
    source.includes("setGlobalDispatcher("),
    "必须用 setGlobalDispatcher 放宽 headersTimeout",
  );
  const ms = source.match(/headersTimeout:\s*([\d_]+)/);
  assert.ok(ms, "找不到 headersTimeout 取值");
  assert.ok(
    Number(ms[1].replace(/_/g, "")) >= 600_000,
    "headersTimeout=" + ms[1] + "ms 太小：mac 包 11.6 MB 实测要 5 分钟以上",
  );

  // 反向约束：按调用点禁止 AbortSignal.timeout 兜底（注释里解释不算）
  const signalCalls = source
    .split("\n")
    // 注释（// 与 JSDoc 的 *）里解释「为什么不能用它」不算违规
    .filter((line) => !/^\s*(\/\/|\*|\/\*)/.test(line))
    .filter((line) => line.includes("AbortSignal.timeout"));
  assert.deepEqual(
    signalCalls,
    [],
    "AbortSignal.timeout 不能延长 undici 的 headersTimeout，不要用它兜底",
  );
});

// 0.2.3 的清单里 darwin-aarch64 / darwin-x86_64 指向同一个 universal 包，
// uploads 用数组 push 导致包和 sig 各上传两遍（Gitee release 里各有两份附件）。
// 这条用例直接构造双 darwin 清单，验的是真实收集逻辑，不是源码里有没有 Set。
test("两个 darwin 架构共用 universal 包时，待上传附件只列一次", async () => {
  const { buildGiteePlan } = await import("./publish-gitee.mjs");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "timerbox-gitee-test-"));
  try {
    const dir = path.join(root, "src-tauri/target/universal-apple-darwin/release/bundle/macos");
    fs.mkdirSync(dir, { recursive: true });
    const pkg = path.join(dir, "TimerBox.app.tar.gz");
    fs.writeFileSync(pkg, "universal bundle");
    fs.writeFileSync(`${pkg}.sig`, "signature");
    const manifest = {
      version: "0.2.3",
      platforms: Object.fromEntries(
        ["darwin-aarch64", "darwin-x86_64"].map((p) => [
          p,
          {
            signature: "signature",
            url: "https://github.com/lzul/timerbox/releases/download/v0.2.3/TimerBox.app.tar.gz",
          },
        ]),
      ),
    };
    const plan = buildGiteePlan(manifest, root);
    assert.deepEqual(Object.keys(plan.platforms).sort(), ["darwin-aarch64", "darwin-x86_64"]);
    assert.equal(
      plan.uploads.length,
      2,
      `同一份 universal 包被列了 ${plan.uploads.length} 次：${plan.uploads.join(", ")}`,
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

// 镜像 job 建 release 时 target_commitish 不能写死 master：Gitee 的 master
// 可能落后于本次发布（本地推 Gitee 被 pre-push 门禁拖慢时就会发生），
// 用它建 release 会让新标签指向上一版提交（0.9.0 踩过）。
test("Gitee 建 release 的 target_commitish 不写死 master，优先用发布提交", async () => {
  const fs = await import("node:fs/promises");
  const source = await fs.readFile(new URL("./publish-gitee.mjs", import.meta.url), "utf8");
  assert.ok(
    !/target_commitish:\s*process\.env\.GITEE_BRANCH\s*\|\|\s*"master"/.test(source),
    "target_commitish 不能回退到写死的 master",
  );
  assert.ok(
    /target_commitish:[\s\S]{0,220}GITHUB_SHA/.test(source) &&
      /\["rev-parse",\s*"HEAD"\]/.test(source),
    "target_commitish 应来自本次发布提交（GITHUB_SHA 或 git HEAD）",
  );
});
