#!/usr/bin/env node
/**
 * mac 发布包的最后一道门：签名、公证、装订（staple）都要真的成立。
 *
 * ## 为什么不能只看「tauri build 成功了」
 *
 * `tauri build` 在没有签名身份时**照样产出 .app 和 DMG**，只是签名缺失或变成
 * ad-hoc。这种包装到用户机器上会被 Gatekeeper 拒绝，提示「已损坏，应移到废纸篓」——
 * 比构建失败糟得多：构建失败我们知道，用户下载后打不开就只是流失。
 *
 * 所以这里逐项用系统工具验证，任何一项不成立就退出 1：
 * - `codesign --verify --deep --strict`：签名完整性（含内部二进制）
 * - `codesign -dv` 里必须有 `Authority=Developer ID Application`：不是 ad-hoc
 * - `spctl --assess -t exec`：Gatekeeper 判定可通过（未公证的包这里会红）
 * - `stapler validate`：公证票据已装订，断网也能首次启动
 *
 * ## 只在 mac 上跑
 *
 * 这些工具 macOS 独有。Windows 门禁不调用它。
 *
 * 用法：
 *   node scripts/verify-mac-release.mjs
 *   node scripts/verify-mac-release.mjs --app path/to/TimerBox.app --dmg path/to/TimerBox.dmg
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { bundleCandidates } from "./release-paths.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

// codesign 与 spctl 把结果写在 stderr，成功时也是。只取 stdout 会把「通过」
// 读成「没有输出」，进而误报失败 —— 必须把两路合并。
function run(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8" });
  const out = `${result.stdout || ""}${result.stderr || ""}`.trim();
  return { ok: result.status === 0, out };
}

function findInBundles(suffix) {
  for (const dir of bundleCandidates(root, "darwin-aarch64")) {
    if (!existsSync(dir)) continue;
    const hit = readdirSync(dir).find((name) => name.endsWith(suffix));
    if (hit) return join(dir, hit);
  }
  return null;
}
function main() {
  const argv = process.argv.slice(2);
  const argOf = (flag) => {
    const i = argv.indexOf(flag);
    return i > -1 ? argv[i + 1] : undefined;
  };

  const conf = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"));
  const product = conf.productName || "TimerBox";

  let app = argOf("--app") ? resolve(argOf("--app")) : findInBundles(`${product}.app`);
  const dmg = argOf("--dmg") ? resolve(argOf("--dmg")) : findInBundles(`${product}.dmg`);
  const archive = findInBundles(".app.tar.gz");

  const problems = [];
  let cleanup = null;

  // .app 只存在于构建目录；若被清掉了，从 updater 包里解开再验。
  if (!app || !existsSync(app)) {
    if (!archive) {
      console.error(`❌ 既找不到 ${product}.app，也找不到更新包 .app.tar.gz`);
      process.exit(1);
    }
    cleanup = mkdtempSync(join(tmpdir(), "timerbox-mac-verify-"));
    const unpacked = run("tar", ["-xzf", archive, "-C", cleanup]);
    if (!unpacked.ok) {
      console.error(`❌ 解包 ${basename(archive)} 失败：\n${unpacked.out}`);
      process.exit(1);
    }
    app = join(cleanup, `${product}.app`);
    console.log(`（构建目录里没有 .app，已从 ${basename(archive)} 解出用于校验）`);
  }

  if (!existsSync(app)) problems.push(`找不到 .app：${app}`);
  if (!dmg || !existsSync(dmg)) problems.push(`找不到 DMG：${dmg ?? `${product}.dmg`}`);
  if (!archive) problems.push("找不到 .app.tar.gz（更新通道需要它）");
  if (archive && !existsSync(`${archive}.sig`)) problems.push("更新包缺少 .sig");

  if (existsSync(app)) {
    const verify = run("codesign", ["--verify", "--deep", "--strict", "--verbose=2", app]);
    if (!verify.ok) problems.push(`codesign 校验失败：\n${verify.out}`);

    const info = run("codesign", ["-dv", "--verbose=4", app]);
    const text = `${info.out}`;
    if (!/Authority=Developer ID Application/.test(text)) {
      problems.push(
        "签名不是 Developer ID Application（可能是 ad-hoc 或未签名）：\n" +
          text.split("\n").filter((l) => /Authority|Signature|Identifier/.test(l)).join("\n"),
      );
    }
    if (/flags=.*adhoc/.test(text)) problems.push("签名是 ad-hoc，不能用于分发");

    const gate = run("spctl", ["--assess", "--type", "exec", "--verbose=4", app]);
    if (!gate.ok || !/accepted/.test(gate.out)) {
      problems.push(`Gatekeeper 拒绝（多半是没公证）：\n${gate.out}`);
    }

    const stapled = run("xcrun", ["stapler", "validate", app]);
    if (!stapled.ok) {
      problems.push(`公证票据未装订到 .app：\n${stapled.out}`);
    }
  }

  if (dmg && existsSync(dmg)) {
    const stapled = run("xcrun", ["stapler", "validate", dmg]);
    if (!stapled.ok) problems.push(`公证票据未装订到 DMG：\n${stapled.out}`);
    const signed = run("codesign", ["--verify", dmg]);
    if (!signed.ok) problems.push(`DMG 签名校验失败：\n${signed.out}`);
  }

  if (cleanup) rmSync(cleanup, { recursive: true, force: true });

  if (problems.length) {
    console.error(`mac 发布包校验失败：\n${problems.map((p) => `  - ${p}`).join("\n")}`);
    console.error(
      "\n对照清单：APPLE_CERTIFICATE / APPLE_CERTIFICATE_PASSWORD / APPLE_SIGNING_IDENTITY\n" +
        "（签名）与 APPLE_ID / APPLE_PASSWORD / APPLE_TEAM_ID（公证）都要配齐，\n" +
        "见 docs/mac-release.md。",
    );
    process.exit(1);
  }
  console.log("mac 发布包校验通过：签名有效、Gatekeeper 放行、公证票据已装订");
}

main();
