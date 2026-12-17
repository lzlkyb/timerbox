import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { releaseTagMessage, tagIncludesMacos } from "./release-scope.mjs";
import { tagFor, backfillArgs } from "./release-macos.mjs";

test("tag 注解带 macos=true 才算发 macOS，普通 tag 默认不发", () => {
  assert.equal(tagIncludesMacos("v0.3.2"), false);
  assert.equal(tagIncludesMacos("v0.3.2\n\nmacos=true"), true);
  assert.equal(tagIncludesMacos("v0.3.2\n\nmacos=1"), true);
  assert.equal(tagIncludesMacos("v0.3.2\n\nmacos=false"), false);
  assert.equal(tagIncludesMacos(""), false);
  assert.equal(tagIncludesMacos(undefined), false);
});

test("release.mjs 写 tag 与 preflight 读 tag 用同一份格式", () => {
  const off = releaseTagMessage("0.3.2", false);
  const on = releaseTagMessage("0.3.2", true);
  assert.equal(off, "v0.3.2");
  assert.equal(tagIncludesMacos(off), false);
  assert.equal(tagIncludesMacos(on), true);
});

test("单独补发 macOS 触发的是已有 tag 上的 build.yml（macos=true），不是重打 Windows", () => {
  assert.equal(tagFor("0.3.2"), "v0.3.2");
  assert.equal(tagFor("v0.3.2"), "v0.3.2");
  assert.deepEqual(backfillArgs("v0.3.2"), [
    "workflow",
    "run",
    "build.yml",
    "--ref",
    "v0.3.2",
    "-f",
    "macos=true",
  ]);
});

test("工作流守卫：macOS 默认不发，release-macos 必须受 preflight 的 mac 输出控制", () => {
  // 统一成 LF：Windows 检出的工作区是 CRLF，按 "\n" 拼接的断言会无端失败
  const workflow = fs
    .readFileSync(new URL("../.github/workflows/build.yml", import.meta.url), "utf8")
    .replace(/\r\n/g, "\n");
  const jobBlock = (name) => {
    const start = workflow.search(new RegExp("^  " + name + ":\\s*$", "m"));
    assert.notEqual(start, -1, "找不到 job " + name);
    const rest = workflow.slice(start + 1);
    const next = rest.search(/^  [a-zA-Z0-9_-]+:\s*$/m);
    return next === -1 ? rest : rest.slice(0, next);
  };
  const preflight = jobBlock("preflight");
  assert.ok(
    preflight.includes("release-scope.mjs") && preflight.includes("outputs:"),
    "preflight 必须读 tag 注解算出 mac 开关并声明成 job 输出",
  );
  assert.ok(
    /if:\s*needs\.preflight\.outputs\.mac == 'true'/.test(jobBlock("release-macos")),
    "release-macos 不能无条件跑：必须只在 mac 开关为 true 时构建",
  );
  // 默认不发时 release-macos 是 skipped，publish 需要这个条件才不被 skipped 依赖卡住
  const publish = jobBlock("publish");
  assert.ok(
    publish.includes("!failure()") && publish.includes("!cancelled()"),
    "publish 必须允许被跳过的 release-macos 不阻塞发布，同时不吞掉真实失败",
  );
  assert.ok(
    publish.includes("--require windows-x86_64\n") &&
      publish.includes("else\n            node scripts/verify-update-artifacts.mjs --require windows-x86_64"),
    "默认仅 Windows 时校验只能要求 windows-x86_64，三平台齐全只在 mac 开关为 true 时要求",
  );
  assert.ok(
    !/warm-macos:/.test(workflow),
    "macOS 默认不发，不该每次 push 默认分支都烧一台 mac runner 预热",
  );
});
