import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { buildPolicy } from "./generate-update-policy.mjs";
import { validateArtifacts } from "./verify-update-artifacts.mjs";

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
    assert.ok(validateArtifacts(f.root).some((p) => p.includes("缺少 windows-x86_64")));
    f.manifest.platforms["windows-x86_64"].url = "not-url";
    f.write("dist/updater.json", f.manifest);
    assert.ok(validateArtifacts(f.root).some((p) => p.includes("URL 非法")));
  } finally { fs.rmSync(f.root, { recursive: true, force: true }); }
});
