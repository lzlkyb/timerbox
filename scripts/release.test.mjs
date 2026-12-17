import assert from "node:assert/strict";
import fs from "node:fs/promises";
import test from "node:test";
import {
  bumpVersion,
  compareVersion,
  insertVersionRow,
  promoteUnreleased,
  summaryOf,
} from "./release.mjs";

const changelog = [
  "# 更新日志",
  "",
  "## [Unreleased]",
  "",
  "### 更新摘要",
  "任务可以交给云端代跑，电脑关着也能按时执行。",
  "",
  "### 新增",
  "",
  "- **站点签到可以建任务了**：以前只能刷步，现在列表里能建站点签到。",
  "",
  "### 修复",
  "",
  "- **换账号后不会再用旧登录状态**：以前切了账号，云端可能还拿着上一份凭据去跑。",
  "",
  "## [0.2.2] - 2026-12-11",
  "",
  "### 更新摘要",
  "图标换成暖棕描边。",
  "",
].join("\n");

test("版本号按 patch / minor / major 递增", () => {
  assert.equal(bumpVersion("0.2.2", "patch"), "0.2.3");
  assert.equal(bumpVersion("0.2.2", "minor"), "0.3.0");
  assert.equal(bumpVersion("0.2.2", "major"), "1.0.0");
});

test("显式指定版本时原样采用，容忍 v 前缀", () => {
  assert.equal(bumpVersion("0.2.2", "patch", "0.5.1"), "0.5.1");
  assert.equal(bumpVersion("0.2.2", "patch", "v0.5.1"), "0.5.1");
});

test("比较按数值而不是字符串：0.10.0 大于 0.9.0", () => {
  assert.equal(compareVersion("0.10.0", "0.9.0"), 1);
  assert.equal(compareVersion("0.2.2", "0.2.2"), 0);
  assert.equal(compareVersion("0.2.1", "0.2.2"), -1);
});

test("把 [Unreleased] 抬成正式版本段：只改标题行", () => {
  const out = promoteUnreleased(changelog, "0.3.0", "2026-12-13");
  assert.ok(out.includes("## [0.3.0] - 2026-12-13"));
  assert.ok(!out.includes("[Unreleased]"));
  // 手写的条目必须原样保留：脚本重排过一次，就没人敢再手改了
  assert.ok(out.includes("**站点签到可以建任务了**：以前只能刷步，现在列表里能建站点签到。"));
  assert.ok(out.includes("## [0.2.2] - 2026-12-11"));
});

// Windows 上是 CRLF，而 `$` 只认字符串真正的结尾：不先归一化就会静默丢段
test("CRLF 归一化后能认出 [Unreleased]", () => {
  const normalized = changelog.replace(/\n/g, "\r\n").replace(/\r\n/g, "\n");
  const out = promoteUnreleased(normalized, "0.3.0", "2026-12-13");
  assert.ok(out.includes("## [0.3.0] - 2026-12-13"));
});

test("没有 [Unreleased] 段时返回 null，由调用方中止", () => {
  assert.equal(promoteUnreleased("## [0.1.0] - 2026-01-01\n", "0.2.0", "2026-12-13"), null);
});

test("摘要取 Unreleased 里「更新摘要」的第一句", () => {
  assert.equal(summaryOf(changelog), "任务可以交给云端代跑，电脑关着也能按时执行。");
});

test("没有摘要段时返回空串，不拿第一条条目顶替", () => {
  const noSummary = "## [Unreleased]\n\n### 新增\n\n- **某条**：说明。\n";
  assert.equal(summaryOf(noSummary), "");
});

const readme = [
  "## 自动更新",
  "",
  "### 版本历史",
  "",
  "| 版本 | 日期 | 摘要 |",
  "| --- | --- | --- |",
  "| v0.2.2 | 2026-12-11 | 图标换成暖棕描边。 |",
  "",
  "## 从源码构建",
  "",
].join("\n");

test("README 版本表：插在分隔行之后，最新在上", () => {
  const out = insertVersionRow(readme, "0.3.0", "2026-12-13", "云端代跑。");
  const rows = out.split("\n").filter((line) => line.startsWith("| v"));
  assert.equal(rows[0], "| v0.3.0 | 2026-12-13 | 云端代跑。 |");
  assert.ok(rows[1].includes("v0.2.2"));
});

// 摘要里出现竖线会把表格撑成多列，整张表就散了
test("摘要里的竖线换成全角", () => {
  const out = insertVersionRow(readme, "0.3.0", "2026-12-13", "支持 A | B");
  assert.ok(out.includes("支持 A ｜ B"));
});

test("README 里找不到版本表时返回 null，由调用方中止", () => {
  assert.equal(insertVersionRow("# 没有表格\n", "0.3.0", "2026-12-13", "x"), null);
});

// 发版门禁曾经用 execFileSync("npx", ...)：Windows 上 npx 只有 npx.cmd，
// execFileSync 不补扩展名 → spawnSync ENOENT，发版在门禁第一步就断，
// 而此时版本号已经被改成新版本，留下半成品工作区。这条守卫盯住调用方式。
test("门禁命令不直接调 npx：Windows 上会 ENOENT", async () => {
  const source = await fs.readFile(new URL("./release.mjs", import.meta.url), "utf8");
  // 只认真正的调用点 run("npx", ...)，注释里提到 npx 不算
  const calls = source.split("\n").filter((line) => /run\(\s*["']npx["']/.test(line));
  assert.deepEqual(calls, [], `发现直接 spawn npx 的调用：\n${calls.join("\n")}`);
});

test("门禁改用 node 跑本地入口，不依赖 PATH 里的包装脚本", async () => {
  const source = await fs.readFile(new URL("./release.mjs", import.meta.url), "utf8");
  assert.ok(
    source.includes("node_modules/typescript/bin/tsc"),
    "tsc 应通过本地 JS 入口调用",
  );
  assert.ok(
    source.includes("node_modules/vitest/vitest.mjs"),
    "vitest 应通过本地 JS 入口调用",
  );
});

// `git push --follow-tags` 只带 annotated tag。用 lightweight tag 时：
// push 返回 0、远端 master 也更新了，但 refs/tags/vX.Y.Z 查不到，
// CI 的 tag 触发条件不满足 —— 看起来发完了，其实一次构建都没起。
test("发版 tag 必须是 annotated，且显式推送 refs/tags", async () => {
  const source = await fs.readFile(new URL("./release.mjs", import.meta.url), "utf8");
  assert.ok(
    /\["tag",\s*"-a",/.test(source),
    "git tag 必须带 -a（annotated），否则 --follow-tags 不会推它",
  );
  assert.ok(
    /refs\/tags\/v\$\{next\}/.test(source),
    "必须显式推送 refs/tags/vX.Y.Z，不能依赖 --follow-tags",
  );
  // 只查真正的调用点：注释里解释「为什么不用 --follow-tags」不算违规
  const followTagCalls = source
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("//"))
    .filter((line) => line.includes("--follow-tags"));
  assert.deepEqual(followTagCalls, [], "不要再用 --follow-tags：它对 lightweight tag 静默无效");
});

// 发版脚本自己跑过 clippy + cargo test 后，把提交与 tag 的签名记进
// .git/timerbox-prepush-verified；紧接着两次 git push 命中 pre-push 快通道。
// 签名算法必须与 .githooks/pre-push 的 `git hash-object --stdin` 完全一致，
// 否则记了也不算数（推上去又全量跑 5~6 分钟），这里用已知值钉住。
test("pre-push 快通道签名：与 git hash-object 对同一组 sha 输出一致", async () => {
  const { prepushSignature } = await import("./release.mjs");
  assert.equal(
    prepushSignature(["45efb5908ee88089ecfc520a85a6062ea9bb9a14"]),
    "8aa4ba39e070b61cf5f104e29eb5fa7f33da825f",
  );
  assert.equal(
    prepushSignature(["43597aea34bef88d92bb590083f06f74fa254873"]),
    "7e4202b00802c6b35c170a5b857920680cf2e0af",
  );
  // 输入顺序不影响结果（pre-push 里是 sort -u 后的列表）
  assert.equal(
    prepushSignature(["a".repeat(40), "b".repeat(40)]),
    prepushSignature(["b".repeat(40), "a".repeat(40)]),
  );
});

test("发版脚本在打 tag 之后记账，且 dry-run / 跳过门禁时不做", async () => {
  const source = await fs.readFile(new URL("./release.mjs", import.meta.url), "utf8");
  assert.ok(source.includes("timerbox-prepush-verified"), "必须写进 pre-push 读的那个文件");
  assert.ok(
    /if \(!SKIP_TESTS\) \{[\s\S]{0,400}recordPrePushVerified/.test(source),
    "只有真正跑过门禁才记账：--skip-tests / dry-run 不能给提交背书",
  );
  // 必须在 tag 之后、push 之前（从调用点开始找，函数定义在文件前面）
  const tagAt = source.indexOf('run("git", ["tag", "-a"');
  const callAt = source.indexOf("recordPrePushVerified(shas)", tagAt);
  const pushAt = source.indexOf('run("git", ["push"', tagAt);
  assert.ok(tagAt > 0 && callAt > tagAt && callAt < pushAt, "记账顺序应为 tag → 记账 → push");
});

// v0.3.1 实测：把「策略真实验签」放在 Windows 打包 job 里跑 cargo test，
// 打包机缓存是 release 形态，要冷编译 debug 测试目标，白花约 4 分钟。
// 现在改为在 check job（tag 时）先生成策略，随后的 Rust 测试自然做真实验签。
test("策略真实验签在 check job 做，不在打包 job 里重跑 cargo test", async () => {
  const workflow = await fs.readFile(
    new URL("../.github/workflows/build.yml", import.meta.url),
    "utf8",
  );
  const jobBlock = (name) => {
    const re = new RegExp("^  " + name + ":\s*$", "m");
    const start = workflow.search(re);
    assert.notEqual(start, -1, "找不到 job " + name);
    const rest = workflow.slice(start + 1);
    const next = rest.search(/^  [a-zA-Z0-9_-]+:\s*$/m);
    return next === -1 ? rest : rest.slice(0, next);
  };
  const check = jobBlock("check");
  const windows = jobBlock("release-windows");
  assert.ok(
    check.includes("generate-update-policy.mjs") && check.includes("cargo test"),
    "check job 必须先（仅 tag）生成策略，再由 cargo test 真实验签",
  );
  assert.ok(
    !windows.includes("generated_policy_fixture_verifies_when_present"),
    "打包 job 不该再跑策略验签的 cargo test：改成在 check 里零成本验",
  );
});

// macOS 版默认不发：交互询问的默认答案必须是「否」（--yes / 管道直接返回 fallback），
// 否则无人值守发版会自动触发 14 分钟的 mac 构建。
test("macOS 默认不发：询问默认值为 n，--mac 强制带上，--no-mac 跳过询问", async () => {
  const source = await fs.readFile(new URL("./release.mjs", import.meta.url), "utf8");
  assert.ok(
    /这次一起发 macOS 版吗[\s\S]{0,120}"n",\s*\)/.test(source),
    "询问 macOS 的默认答案必须是 n",
  );
  assert.ok(source.includes('hasFlag("--mac")'), "需要 --mac 显式选择同时发 macOS");
  assert.ok(source.includes('hasFlag("--no-mac")'), "需要 --no-mac 跳过询问");
  assert.ok(
    source.includes("releaseTagMessage(next, includeMacos)"),
    "tag 注解必须带上是否发 macOS 的标记供 CI preflight 读取",
  );
});
