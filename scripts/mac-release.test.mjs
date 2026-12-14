/**
 * mac 发布链的守卫测试。
 *
 * 这些用例钉的是「不会在本机被发现的那类错误」：清单写错平台、两个平台互相
 * 覆盖条目、把 DMG 当成更新包写进清单。它们在 Windows 上跑，但保护的是 mac 用户。
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { combineManifests, macPlatformsFor } from "./generate-updater-json.mjs";
import { bundleCandidates } from "./release-paths.mjs";
import { validateArtifacts } from "./verify-update-artifacts.mjs";

const entry = (signature, file) => ({
  signature,
  url: `https://github.com/lzlkyb/timerbox/releases/download/v0.3.0/${file}`,
});
const mirrorEntry = (signature, file) => ({
  signature,
  url: `https://gitee.com/lzul/timerbox/releases/download/v0.3.0/${file}`,
});

test("两份清单相加：各平台条目都在，同签名去重", () => {
  const merged = combineManifests([
    {
      version: "0.3.0",
      notes: "说明",
      platforms: { "windows-x86_64": entry("win-sig", "TimerBox.exe") },
    },
    {
      version: "0.3.0",
      notes: "",
      platforms: {
        "darwin-aarch64": entry("mac-sig", "TimerBox.app.tar.gz"),
        "darwin-x86_64": entry("mac-sig", "TimerBox.app.tar.gz"),
      },
    },
  ]);
  assert.deepEqual(Object.keys(merged.platforms).sort(), [
    "darwin-aarch64",
    "darwin-x86_64",
    "windows-x86_64",
  ]);
  assert.equal(merged.notes, "说明", "notes 取第一份非空的");
  assert.equal(merged.platforms["darwin-x86_64"].signature, "mac-sig");
});

test("同一平台两份清单签名不同时拒绝合并", () => {
  assert.throws(
    () =>
      combineManifests([
        { version: "0.3.0", platforms: { "darwin-aarch64": entry("a", "A.app.tar.gz") } },
        { version: "0.3.0", platforms: { "darwin-aarch64": entry("b", "A.app.tar.gz") } },
      ]),
    /签名不同/,
  );
});

test("版本不一致时拒绝合并", () => {
  assert.throws(
    () =>
      combineManifests([
        { version: "0.3.0", platforms: {} },
        { version: "0.3.1", platforms: {} },
      ]),
    /版本不一致/,
  );
});

test("读不出可执行文件时按构建机架构兜底，不臆造两个平台", () => {
  const keys = macPlatformsFor(path.join(os.tmpdir(), "definitely-not-here", "TimerBox"));
  assert.equal(keys.length, 1);
  assert.match(keys[0], /^darwin-(aarch64|x86_64)$/);
});

test("产物目录按平台分派，darwin 优先找 universal", () => {
  const root = path.join(os.tmpdir(), "timerbox-paths");
  assert.ok(bundleCandidates(root, "windows-x86_64")[0].endsWith(path.join("bundle", "nsis")));
  assert.match(bundleCandidates(root, "darwin-aarch64")[0], /universal-apple-darwin/);
});

function fixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "timerbox-mac-test-"));
  const write = (name, value) => {
    const file = path.join(root, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, typeof value === "string" ? value : JSON.stringify(value));
  };
  const platforms = {
    "windows-x86_64": entry("win-sig", "TimerBox_0.3.0_x64-setup.exe"),
    "darwin-aarch64": entry("mac-sig", "TimerBox.app.tar.gz"),
    "darwin-x86_64": entry("mac-sig", "TimerBox.app.tar.gz"),
  };

  write("src-tauri/tauri.conf.json", { version: "0.3.0", productName: "TimerBox" });
  write("dist/updater.json", { version: "0.3.0", platforms });
  write("dist/updater-gitee.json", {
    version: "0.3.0",
    platforms: Object.fromEntries(
      Object.entries(platforms).map(([key, value]) => [key, mirrorEntry(value.signature, value.url.split("/").pop())]),
    ),
  });
  write("dist/update-policy.json", {
    schema: 1,
    latestVersion: "0.3.0",
    minSupportedVersion: "0.1.0",
    enforced: false,
    updatedAt: "2026-12-13T00:00:00Z",
    expiresAt: "2026-12-20T00:00:00Z",
    graceUntil: "2026-12-15T00:00:00Z",
  });
  write("dist/update-policy.json.sig", "policy-sig");

  // Windows 与 mac 各一份产物，放在各自真实构建目录里
  write("src-tauri/target/release/bundle/nsis/TimerBox_0.3.0_x64-setup.exe", "exe");
  write("src-tauri/target/release/bundle/nsis/TimerBox_0.3.0_x64-setup.exe.sig", "win-sig");
  write(
    "src-tauri/target/universal-apple-darwin/release/bundle/macos/TimerBox.app.tar.gz",
    "tar",
  );
  write(
    "src-tauri/target/universal-apple-darwin/release/bundle/macos/TimerBox.app.tar.gz.sig",
    "mac-sig",
  );

  return { root, platforms };
}

test("三平台齐全时放行", () => {
  const f = fixture();
  try {
    assert.deepEqual(
      validateArtifacts(f.root, {
        require: ["windows-x86_64", "darwin-aarch64", "darwin-x86_64"],
      }),
      [],
    );
  } finally {
    fs.rmSync(f.root, { recursive: true, force: true });
  }
});

test("要求三平台但缺 mac 时点名报错", () => {
  const f = fixture();
  try {
    const manifest = { version: "0.3.0", platforms: { "windows-x86_64": f.platforms["windows-x86_64"] } };
    fs.writeFileSync(path.join(f.root, "dist/updater.json"), JSON.stringify(manifest));
    const problems = validateArtifacts(f.root, {
      require: ["windows-x86_64", "darwin-aarch64", "darwin-x86_64"],
    });
    assert.ok(problems.some((p) => p.includes("缺少 darwin-aarch64")));
    assert.ok(problems.some((p) => p.includes("缺少 darwin-x86_64")));
  } finally {
    fs.rmSync(f.root, { recursive: true, force: true });
  }
});

test("mac 条目指向 DMG 时拒绝：更新通道只认 .app.tar.gz", () => {
  const f = fixture();
  try {
    const manifest = {
      version: "0.3.0",
      platforms: {
        ...f.platforms,
        "darwin-aarch64": entry("mac-sig", "TimerBox.dmg"),
      },
    };
    fs.writeFileSync(path.join(f.root, "dist/updater.json"), JSON.stringify(manifest));
    fs.writeFileSync(path.join(f.root, "dist/updater-gitee.json"), JSON.stringify(manifest));
    const problems = validateArtifacts(f.root);
    assert.ok(problems.some((p) => p.includes("应为 .app.tar.gz")));
  } finally {
    fs.rmSync(f.root, { recursive: true, force: true });
  }
});

// tauri 的 bundler 把每一个 [[bin]] 都当成要打进 .app 的文件去复制。
// universal 构建只对主二进制做 lipo，第二个 bin 在合并目录里不存在，
// mac 打包直接失败：
//   failed to bundle project: Failed to copy binary from ".../release/phase1"
// Windows 不受影响（非 universal），所以这个坑在 Windows 上永远发现不了 ——
// 正好是「在 Windows 跑、保护 mac 用户」这一类。辅助工具放 examples/。
test("Cargo.toml 只有一个 bin：多出来的会在 mac universal 打包时炸", async () => {
  const { execFileSync } = await import("node:child_process");
  const meta = JSON.parse(
    execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
      cwd: "src-tauri",
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    }),
  );
  const bins = meta.packages[0].targets.filter((t) => t.kind.includes("bin")).map((t) => t.name);
  assert.deepEqual(
    bins,
    [meta.packages[0].default_run],
    `除 default-run 外还有 bin：${bins.join(", ")}。` +
      "它们会被 bundler 复制进 .app，而 universal 合并目录里没有对应的架构文件。",
  );
});
