import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const script = path.join(root, "scripts", "generate-updater-json.mjs");
const workflow = readFileSync(
  path.join(root, ".github", "workflows", "build.yml"),
  "utf8",
);

/** 造一个最小的临时仓库结构：tauri.conf.json + 带签名的 nsis 产物 + 可选更新说明 */
function fixture({ notes } = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), "timerbox-updater-"));
  mkdirSync(path.join(dir, "src-tauri"), { recursive: true });
  writeFileSync(
    path.join(dir, "src-tauri", "tauri.conf.json"),
    JSON.stringify({ version: "9.9.9" }),
    "utf8",
  );
  const nsis = path.join(dir, "src-tauri", "target", "release", "bundle", "nsis");
  mkdirSync(nsis, { recursive: true });
  writeFileSync(path.join(nsis, "TimerBox.exe"), "exe", "utf8");
  writeFileSync(path.join(nsis, "TimerBox.exe.sig"), "SIG-123", "utf8");
  if (notes !== undefined) {
    mkdirSync(path.join(dir, "dist"), { recursive: true });
    writeFileSync(path.join(dir, "dist", "update-notes.txt"), notes, "utf8");
  }
  return dir;
}

function run(dir, args = []) {
  return spawnSync(process.execPath, [script, "--root", dir, ...args], {
    encoding: "utf8",
  });
}

test("有 update-notes.txt 时把说明写进 updater.json", () => {
  const dir = fixture({ notes: "### 更新摘要\n修好了更新弹窗没说明的问题。\n" });
  try {
    const result = run(dir);
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(
      readFileSync(path.join(dir, "dist", "updater.json"), "utf8"),
    );
    assert.equal(manifest.version, "9.9.9");
    assert.equal(manifest.notes, "### 更新摘要\n修好了更新弹窗没说明的问题。");
    assert.equal(manifest.platforms["windows-x86_64"].signature, "SIG-123");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("缺 update-notes.txt 时拒绝写出空说明清单", () => {
  const dir = fixture();
  try {
    const result = run(dir);
    assert.notEqual(result.status, 0, "缺更新说明必须失败，不能带 ⚠️ 继续");
    assert.match(result.stderr, /update-notes\.txt/);
    assert.equal(
      existsSync(path.join(dir, "dist", "updater.json")),
      false,
      "失败时不能留下半成品清单",
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("--allow-empty-notes 只给本地调试用", () => {
  const dir = fixture();
  try {
    const result = run(dir, ["--allow-empty-notes"]);
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(
      readFileSync(path.join(dir, "dist", "updater.json"), "utf8"),
    );
    assert.equal(manifest.notes, "");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("--combine 合并清单时取非空 notes，全空则失败", () => {
  const dir = fixture();
  try {
    mkdirSync(path.join(dir, "dist"), { recursive: true });
    const base = { version: "9.9.9", pub_date: "2026-12-17T00:00:00.000Z" };
    const win = {
      ...base,
      notes: "",
      platforms: {
        "windows-x86_64": { signature: "SIG-W", url: "https://example.test/win.exe" },
      },
    };
    const mac = {
      ...base,
      notes: "### 更新摘要\n本次修复。",
      platforms: {
        "darwin-aarch64": { signature: "SIG-M", url: "https://example.test/mac.tar.gz" },
      },
    };
    writeFileSync(path.join(dir, "dist", "win.json"), JSON.stringify(win));
    writeFileSync(path.join(dir, "dist", "mac.json"), JSON.stringify(mac));

    const ok = run(dir, [
      "--combine",
      "dist/win.json",
      "dist/mac.json",
      "--out",
      "dist/combined.json",
    ]);
    assert.equal(ok.status, 0, ok.stderr);
    const merged = JSON.parse(
      readFileSync(path.join(dir, "dist", "combined.json"), "utf8"),
    );
    assert.equal(merged.notes, "### 更新摘要\n本次修复。");
    assert.deepEqual(Object.keys(merged.platforms).sort(), [
      "darwin-aarch64",
      "windows-x86_64",
    ]);

    writeFileSync(
      path.join(dir, "dist", "mac-empty.json"),
      JSON.stringify({ ...mac, notes: "" }),
    );
    const bad = run(dir, [
      "--combine",
      "dist/win.json",
      "dist/mac-empty.json",
      "--out",
      "dist/bad.json",
    ]);
    assert.notEqual(bad.status, 0, "两份清单都没有说明时必须失败");
    assert.equal(existsSync(path.join(dir, "dist", "bad.json")), false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("build.yml 的两个构建 job 都在 tauri build 之后才抽取更新说明", () => {
  // v0.3.1 的根因：release-notes.mjs 写在 tauri build 前面，Vite 清空 dist/
  // 把 update-notes.txt 删掉，清单 notes 为空。顺序必须在工作流里钉死。
  const steps = workflow
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) =>
      /^run: (npx tauri build( --target universal-apple-darwin --bundles app)?|node scripts\/release-notes\.mjs|node scripts\/generate-updater-json\.mjs( .*)?)$/.test(
        line,
      ),
    );
  const builds = steps
    .map((line, index) => (line.startsWith("run: npx tauri build") ? index : -1))
    .filter((index) => index >= 0);
  assert.equal(builds.length, 2, `应找到 Windows/macOS 两个构建：${steps.join(" | ")}`);
  for (const index of builds) {
    assert.match(steps[index + 1] ?? "", /^run: node scripts\/release-notes\.mjs$/);
    assert.match(
      steps[index + 2] ?? "",
      /^run: node scripts\/generate-updater-json\.mjs/,
    );
  }
});
