import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { checkLogos, sha256 } from "./refresh-site-logos.mjs";

const manifest = JSON.parse(readFileSync(new URL("./site-logos.json", import.meta.url), "utf8"));

test("清单里的站点标识与磁盘文件哈希一致", () => {
  const problems = checkLogos(manifest, (path) => readFileSync(new URL("../" + path, import.meta.url)));
  assert.deepEqual(problems, []);
});

test("文件哈希被改动能被发现", () => {
  const fake = { logos: [{ ...manifest.logos[0], sha256: "0".repeat(64) }] };
  const problems = checkLogos(fake, () => Buffer.from("<svg/>"));
  assert.equal(problems.length, 1);
  assert.match(problems[0], /哈希不一致/);
});

test("文件缺失与非 https 来源都会报出", () => {
  const fake = {
    logos: [{ ...manifest.logos[0], source: "http://example.test/logo.svg" }],
  };
  const problems = checkLogos(fake, () => null);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /不存在/);

  const badSource = { logos: [{ ...manifest.logos[0], source: "http://example.test/logo.svg" }] };
  const bytes = Buffer.from("x");
  const second = checkLogos(badSource, () => bytes);
  assert.ok(second.some((line) => /https/.test(line)));
});

test("sha256 与 Node crypto 的结果一致", () => {
  assert.equal(sha256(Buffer.from("abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
});

// 守卫：刷步/Zepp 账号的图标必须是 Zepp Life（原小米运动）官方 App 图标，
// 不是 Zepp 公司（Amazfit 母公司）的 Σ 品牌标。期望值逐字写死，不从被测清单自身读取，
// 否则清单被改回旧来源时断言会跟着一起变、永远绿。
//
// 变红证明（2026-12-20 实测）：把 zepp 条目还原成旧来源（cdn.prod.website-files.com
// 的 Σ 图 sha256 134a4710…）后，本条与「清单里的站点标识与磁盘文件哈希一致」精确变红，
// 其余 4 条全绿；恢复新来源后 6 条全绿。
const ZEPP_LIFE_PNG_SHA256 = "3a80a80c416e55382c5e96477d8d2bd1f5fd3d97b50fb0ffe774589bc711bcb4";
const OLD_ZEPP_COMPANY_SHA256 = "134a4710e37c7933ffe43b45175e0a17c14f62607d426f86b3edf608aa685ec0";

test("Zepp 图标来源是 Zepp Life 官方 App 图标（不是 Zepp 公司品牌标）", () => {
  const zepp = manifest.logos.find((entry) => entry.file === "zepp.png");
  assert.ok(zepp, "清单里应有 zepp.png");
  assert.match(zepp.source, /^https:\/\/is1-ssl\.mzstatic\.com\//, "来源必须是 Apple App Store 图标 CDN");
  assert.doesNotMatch(zepp.source, /cdn\.prod\.website-files\.com/, "来源不能是 Zepp 公司官网 CDN");
  assert.match(zepp.label, /Zepp Life/, "label 应标明是 Zepp Life");
  assert.match(zepp.label, /938688461/, "label 应记录 App Store trackId 便于追溯");
  assert.equal(zepp.sha256, ZEPP_LIFE_PNG_SHA256);
});

test("证伪：旧的 Zepp 公司 Σ 图标哈希确实不是守卫期望值", () => {
  assert.notEqual(OLD_ZEPP_COMPANY_SHA256, ZEPP_LIFE_PNG_SHA256);
});
