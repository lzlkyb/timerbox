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
