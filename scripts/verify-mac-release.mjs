#!/usr/bin/env node
/**
 * mac 发布包校验。**默认按 ad-hoc 路线验**（当前发版方式），
 * 需要真签名时用 `--strict` 切回 Developer ID + 公证那套断言。
 *
 * ## 两条路线
 *
 * | | ad-hoc（默认，当前） | strict（`--strict`） |
 * |---|---|---|
 * | 签名身份 | `signingIdentity: "-"`，无证书 | Developer ID Application |
 * | 公证 / staple | 不需要 | 必须有 |
 * | `spctl` | **预期 rejected，不作失败条件** | 必须 accepted |
 * | 产物 | `.app` + `.app.tar.gz(.sig)` | 另加 DMG |
 *
 * ## 为什么 ad-hoc 下不能拿 spctl 当判据
 *
 * `spctl -a` 判的是「能否通过公证策略」，ad-hoc 包**永远**过不了，清掉隔离属性后
 * 依然是 rejected。但 Gatekeeper 实际只拦带 `com.apple.quarantine` 的包。
 * 这两件事 cc-bridge 已在真实 macOS 上用「带/不带隔离属性各 open 一次」实测过
 * （见其 `.github/workflows/build.yml` 的分发陷阱复验步骤）。
 *
 * 所以 ad-hoc 路线下 spctl 只打印不判断，真正的判据是 `codesign --verify` 通过。
 *
 * ## 只在 mac 上跑
 *
 * codesign / spctl / lipo / stapler 都是 macOS 独有。Windows 门禁不调用它。
 *
 * ## 用法
 *
 *   node scripts/verify-mac-release.mjs                 # ad-hoc（CI 用）
 *   node scripts/verify-mac-release.mjs --strict        # 切回真签名路线
 *   node scripts/verify-mac-release.mjs --app x.app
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

/** Info.plist 里的 CFBundleExecutable：app 名与内部二进制名常常不一致。 */
function executableName(app) {
  const r = run("/usr/libexec/PlistBuddy", [
    "-c",
    "Print :CFBundleExecutable",
    join(app, "Contents", "Info.plist"),
  ]);
  return r.ok ? r.out.trim() : null;
}

function main() {
  const argv = process.argv.slice(2);
  const strict = argv.includes("--strict");
  const argOf = (flag) => {
    const i = argv.indexOf(flag);
    return i > -1 ? argv[i + 1] : undefined;
  };

  const conf = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"));
  const product = conf.productName || "TimerBox";
  const mode = strict ? "strict（Developer ID + 公证）" : "ad-hoc";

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

  // 更新通道必须有 .app.tar.gz 与它的签名 —— 这条与签名路线无关，两条都要。
  if (!archive) problems.push("找不到 .app.tar.gz（更新通道需要它）");
  if (archive && !existsSync(`${archive}.sig`)) problems.push("更新包缺少 .sig");

  // DMG 只在 strict 路线要求。ad-hoc 路线默认不出 dmg（未验证的产物不发）。
  if (strict && (!dmg || !existsSync(dmg))) {
    problems.push(`找不到 DMG：${dmg ?? `${product}.dmg`}`);
  }

  if (existsSync(app)) {
    const verify = run("codesign", ["--verify", "--deep", "--strict", "--verbose=2", app]);
    if (!verify.ok) problems.push(`codesign 校验失败：\n${verify.out}`);

    const info = run("codesign", ["-dv", "--verbose=4", app]);
    const text = info.out;
    // ad-hoc 在 codesign 输出里表现为 flags 带 `adhoc`（部分版本写 Signature=adhoc）。
    const isAdhoc = /flags=.*adhoc/i.test(text) || /Signature=adhoc/i.test(text);

    if (strict) {
      if (!/Authority=Developer ID Application/.test(text)) {
        problems.push(
          "签名不是 Developer ID Application：\n" +
            text.split("\n").filter((l) => /Authority|Signature|Identifier/.test(l)).join("\n"),
        );
      }
      if (isAdhoc) problems.push("签名是 ad-hoc，不能用于正式分发");

      const gate = run("spctl", ["--assess", "--type", "exec", "--verbose=4", app]);
      if (!gate.ok || !/accepted/.test(gate.out)) {
        problems.push(`Gatekeeper 拒绝（多半是没公证）：\n${gate.out}`);
      }
      const stapled = run("xcrun", ["stapler", "validate", app]);
      if (!stapled.ok) problems.push(`公证票据未装订到 .app：\n${stapled.out}`);
    } else {
      // ad-hoc 路线：只要求「确实是 ad-hoc 且签名完整」。
      if (!isAdhoc) {
        problems.push(
          "这份包不是 ad-hoc 签名。要么配置漂了（tauri.conf.json 的 bundle.macOS.signingIdentity），" +
            `要么被环境里的 APPLE_* 变量换成了真签名：\n${text.slice(0, 400)}`,
        );
      }
      console.log("（ad-hoc 路线：spctl 预期 rejected，仅打印不作判据）");
      const gate = run("spctl", ["--assess", "--type", "exec", "--verbose=4", app]);
      const first = (gate.out.split("\n")[0] || "(无输出)").trim();
      console.log(`  spctl: ${first} → ${/accepted/.test(gate.out) ? "accepted" : "rejected（预期）"}`);
    }

    // 架构：universal 包必须两个 slice 都在，否则 Intel 用户装不上。
    const exe = executableName(app);
    if (!exe) {
      problems.push("读不到 Info.plist 的 CFBundleExecutable");
    } else {
      const bin = join(app, "Contents", "MacOS", exe);
      if (!existsSync(bin)) {
        problems.push(`Info.plist 指向的二进制不存在：${bin}`);
      } else {
        const lipo = run("lipo", ["-info", bin]);
        console.log(`  架构: ${lipo.out}`);
        if (process.env.TIMERBOX_EXPECT_UNIVERSAL !== "0") {
          if (!/arm64/.test(lipo.out)) problems.push("缺 arm64 slice（Apple Silicon 装不上）");
          if (!/x86_64/.test(lipo.out)) problems.push("缺 x86_64 slice（Intel 装不上）");
        }
      }
    }
  }

  if (strict && dmg && existsSync(dmg)) {
    const stapled = run("xcrun", ["stapler", "validate", dmg]);
    if (!stapled.ok) problems.push(`公证票据未装订到 DMG：\n${stapled.out}`);
    const signed = run("codesign", ["--verify", dmg]);
    if (!signed.ok) problems.push(`DMG 签名校验失败：\n${signed.out}`);
  }

  if (cleanup) rmSync(cleanup, { recursive: true, force: true });

  if (problems.length) {
    console.error(`mac 发布包校验失败（${mode}）：\n${problems.map((p) => `  - ${p}`).join("\n")}`);
    if (strict) {
      console.error(
        "\nstrict 路线需要 APPLE_CERTIFICATE / APPLE_CERTIFICATE_PASSWORD / APPLE_SIGNING_IDENTITY\n" +
          "与 APPLE_ID / APPLE_PASSWORD / APPLE_TEAM_ID 全部配齐，见 docs/mac-release.md。",
      );
    } else {
      console.error('\nad-hoc 路线只需 tauri.conf.json 里 bundle.macOS.signingIdentity = "-"。');
    }
    process.exit(1);
  }

  console.log(
    strict
      ? "✅ mac 发布包校验通过（strict）：Developer ID 签名、Gatekeeper 放行、公证票据已装订"
      : "✅ mac 发布包校验通过（ad-hoc）：签名完整、universal 架构齐全、更新包与签名都在",
  );
}

main();
