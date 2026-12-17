#!/usr/bin/env node
/**
 * 生成 updater.json（Tauri v2 自动更新清单）。
 *
 * ## 平台 key 不能自己编
 *
 * 它由 `tauri-plugin-updater` 的 `updater_os()`-`updater_arch()` 拼出来：
 * - Windows → `windows-x86_64`
 * - macOS → `darwin-aarch64` / `darwin-x86_64`（**是 darwin，不是 macos**）
 *
 * 写错一个字，客户端就找不到对应条目、永远检测不到更新，而且**不报错**。
 *
 * ## mac 的架构不能按构建机猜
 *
 * CI 在 Apple Silicon 上打 universal 包（x86_64 + arm64 合一）。按 `process.arch`
 * 判定会只写 `darwin-aarch64`，Intel 用户从此收不到更新。这里对 `.app` 里的
 * 可执行文件跑 `lipo -archs`，看到几个架构就写几条 —— 同一份 tar.gz 配两把
 * 相同的签名，这是 Tauri 官方对 universal 包的做法。
 *
 * ## 多平台在不同 job 里构建
 *
 * 各自只看得到自己的产物，后跑的 job 若直接覆写，先跑那个平台的条目就没了。
 * 所以支持两种合并：`--merge`（已有清单 + 本次探测）和 `--combine`（多份清单相加）。
 *
 * 用法：
 *   node scripts/generate-updater-json.mjs
 *   node scripts/generate-updater-json.mjs --target universal-apple-darwin --out dist/updater-darwin.json
 *   node scripts/generate-updater-json.mjs --merge dist/updater.json
 *   node scripts/generate-updater-json.mjs --combine dist/updater.json dist/updater-darwin.json --out dist/updater.json
 *   node scripts/generate-updater-json.mjs --allow-empty-notes   # 仅本地调试
 */
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

const [owner, repo] = (
  process.env.GITHUB_REPOSITORY ||
  `${process.env.TIMERBOX_OWNER || "lzlkyb"}/${process.env.TIMERBOX_REPO || "timerbox"}`
).split("/");

/** 下载基线：CI 可用镜像变量覆盖（国内加速） */
const downloadBase =
  process.env.UPDATER_DOWNLOAD_BASE ||
  `https://github.com/${owner}/${repo}/releases/download`;

function fail(message) {
  console.error(`❌ ${message}`);
  process.exit(1);
}

/** 版本号从 tauri.conf.json 读，那里是打包真正用的值 */
function readVersion(base) {
  const conf = JSON.parse(
    readFileSync(join(base, "src-tauri", "tauri.conf.json"), "utf8"),
  );
  return conf.version;
}

function parseArgs(argv) {
  const args = { combines: [] };
  for (let i = 0; i < argv.length; i++) {
    const flag = argv[i];
    if (flag === "--target") args.target = argv[++i];
    else if (flag === "--out") args.out = argv[++i];
    else if (flag === "--merge") args.merge = argv[++i];
    else if (flag === "--root") args.root = argv[++i];
    else if (flag === "--allow-empty-notes") args.allowEmptyNotes = true;
    else if (flag === "--combine") {
      while (i + 1 < argv.length && !argv[i + 1].startsWith("--")) {
        args.combines.push(argv[++i]);
      }
      if (!args.combines.length) fail("--combine 后面要跟至少一份清单");
    } else fail(`未知参数：${flag}`);
  }
  return args;
}

/**
 * 读 `dist/update-notes.txt`；空说明直接抛错。
 *
 * v0.3.1 踩过：构建会跑 `npm run build`（vite build 默认清空 dist/），
 * 如果 release-notes.mjs 写在 tauri build 之前，update-notes.txt 会被
 * 无声删掉，清单里 notes 为空，用户更新时只看到「本次更新暂无说明」。
 * 所以缺文件/空内容必须让发版失败，而不是打个 ⚠️ 继续。
 */
export function readReleaseNotes(notesFile, { allowEmpty = false } = {}) {
  const notes = existsSync(notesFile) ? readFileSync(notesFile, "utf8").trim() : "";
  if (!notes && !allowEmpty) {
    throw new Error(
      "没有 dist/update-notes.txt（或内容为空），拒绝生成说明为空的更新清单。\n" +
        "   先跑 node scripts/release-notes.mjs —— 必须放在 tauri build 之后，Vite 会清空 dist/。\n" +
        "   本地调试确需空说明时再加 --allow-empty-notes。",
    );
  }
  return notes;
}

/**
 * `.app` 里真正的可执行文件路径。
 *
 * 🔴 不能拿 app 名去掉 `.app` 当二进制名：app 名来自 `productName`，
 * 而 `Contents/MacOS/` 下的文件名来自 Cargo 的 package name，两者常常不一致
 * （TimerBox.app 里装的是 `timerbox`）。写错就 `lipo` 读不到，架构退化成
 * 构建机单架构 —— 清单只写一条平台 key，另一架构的用户从此收不到更新。
 *
 * 优先读 Info.plist 的 CFBundleExecutable；读不到再退回目录里的唯一可执行文件。
 */
export function appBinaryPath(appDir) {
  const macosDir = join(appDir, "Contents", "MacOS");
  try {
    const plist = join(appDir, "Contents", "Info.plist");
    // Info.plist 是二进制 plist，用 PlistBuddy 读；非 mac 上拿不到就往下走
    const name = execFileSync("/usr/libexec/PlistBuddy", ["-c", "Print :CFBundleExecutable", plist], {
      encoding: "utf8",
    }).trim();
    if (name) {
      const candidate = join(macosDir, name);
      if (existsSync(candidate)) return candidate;
    }
  } catch {
    // 非 mac / 没有 PlistBuddy：退回扫目录
  }
  try {
    const files = readdirSync(macosDir);
    const hit = files.find((f) => !f.startsWith(".") && !f.endsWith(".dylib"));
    return hit ? join(macosDir, hit) : null;
  } catch {
    return null;
  }
}

/**
 * 读 `.app` 可执行文件的真实架构。
 *
 * `lipo -archs` 在 universal 包上输出 `x86_64 arm64`，单架构包输出一个。
 * 拿不到（非 mac、文件缺失、没装 lipo）时退回构建机架构——单架构构建下它是对的。
 */
export function macPlatformsFor(appBinary) {  const fallback = [process.arch === "arm64" ? "darwin-aarch64" : "darwin-x86_64"];
  if (!appBinary || !existsSync(appBinary)) return fallback;
  try {
    const archs = execFileSync("lipo", ["-archs", appBinary], { encoding: "utf8" })
      .trim()
      .split(/\s+/);
    const keys = [];
    if (archs.includes("arm64")) keys.push("darwin-aarch64");
    if (archs.includes("x86_64")) keys.push("darwin-x86_64");
    if (keys.length) return keys;
  } catch {
    // lipo 不存在或读不了：按构建机架构走，并在下面打一句提示
    console.warn(`⚠️ 读不出架构（lipo ${appBinary}），按构建机架构 ${fallback[0]} 处理`);
  }
  return fallback;
}

/**
 * 探测本次构建产物。
 * 返回 [{ platforms: string[], file, sigPath }]。
 */
function detectArtifacts(bundleDir) {
  const found = [];
  if (!existsSync(bundleDir)) {
    fail(`找不到构建产物目录：${bundleDir}\n   请先运行 tauri build`);
  }

  // ---- Windows NSIS ----
  const nsisDir = join(bundleDir, "nsis");
  if (existsSync(nsisDir)) {
    // 只看带签名文件的 exe：没有 .sig 说明没开 createUpdaterArtifacts
    for (const file of readdirSync(nsisDir).filter((f) => f.endsWith(".exe"))) {
      const sigPath = join(nsisDir, `${file}.sig`);
      if (!existsSync(sigPath)) continue;
      found.push({
        platforms: ["windows-x86_64"],
        file,
        sigPath,
      });
      break; // 一个平台只需一份
    }
  }

  // ---- macOS .app.tar.gz ----
  const macDir = join(bundleDir, "macos");
  if (existsSync(macDir)) {
    const appName = readdirSync(macDir).find((f) => f.endsWith(".app"));
    const binary = appName ? appBinaryPath(join(macDir, appName)) : null;
    for (const file of readdirSync(macDir).filter((f) => f.endsWith(".app.tar.gz"))) {
      const sigPath = join(macDir, `${file}.sig`);
      if (!existsSync(sigPath)) continue;
      found.push({
        platforms: macPlatformsFor(binary),
        file,
        sigPath,
      });
      break;
    }
  }

  return found;
}

/**
 * 把多份清单相加。同一平台在两份清单里签名不同 → 直接失败：
 * 那意味着两份文件不是同一批产物，静默取后者会让先发布的那份永远下载不到。
 */
export function combineManifests(manifests) {
  if (!manifests.length) throw new Error("没有可合并的清单");
  const version = manifests[0].version;
  const platforms = {};
  for (const manifest of manifests) {
    if (manifest.version !== version) {
      throw new Error(`清单版本不一致：${version} vs ${manifest.version}`);
    }
    for (const [key, entry] of Object.entries(manifest.platforms || {})) {
      const prev = platforms[key];
      if (prev && prev.signature !== entry.signature) {
        throw new Error(`${key} 在两份清单里签名不同，说明不是同一份产物`);
      }
      platforms[key] = entry;
    }
  }
  return {
    version,
    notes: manifests.map((m) => m.notes).find((n) => n && n.trim()) || "",
    pub_date: manifests[0].pub_date || new Date().toISOString(),
    platforms,
  };
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const base = args.root ? resolve(args.root) : root;
  const allowEmptyNotes = Boolean(args.allowEmptyNotes);
  const version = readVersion(base);
  const tag = `v${version}`;
  const outPath = resolve(base, args.out || "dist/updater.json");

  // ---- 纯合并模式：不碰产物目录（CI 的 publish job 在 ubuntu 上就是这种）----
  if (args.combines.length) {
    const manifests = args.combines.map((file) => {
      const path = resolve(base, file);
      if (!existsSync(path)) fail(`找不到清单 ${path}`);
      return JSON.parse(readFileSync(path, "utf8"));
    });
    let combined;
    try {
      combined = combineManifests(manifests);
    } catch (error) {
      fail(error.message);
    }
    if (!combined.notes?.trim() && !allowEmptyNotes) {
      fail(
        "合并后的清单没有任何更新说明（各份清单 notes 均为空），拒绝写出。\n" +
          "   检查各构建 job 是否在 tauri build 之后跑了 release-notes.mjs。",
      );
    }
    mkdirSync(dirname(outPath), { recursive: true });
    writeFileSync(outPath, `${JSON.stringify(combined, null, 2)}\n`, "utf8");
    console.log(`✅ 已合并 ${manifests.length} 份清单 → ${outPath}`);
    for (const key of Object.keys(combined.platforms)) console.log(`  ${key}`);
    return;
  }

  const bundleDir = args.target
    ? join(base, "src-tauri", "target", args.target, "release", "bundle")
    : join(base, "src-tauri", "target", "release", "bundle");

  const artifacts = detectArtifacts(bundleDir);
  if (artifacts.length === 0) {
    fail(
      "没有找到任何带签名的构建产物。\n" +
        "   检查 tauri.conf.json 里 bundle.createUpdaterArtifacts 是否为 true，\n" +
        "   以及构建时是否设置了 TAURI_SIGNING_PRIVATE_KEY。",
    );
  }

  const platforms = {};
  for (const artifact of artifacts) {
    const signature = readFileSync(artifact.sigPath, "utf8").trim();
    // 空签名会让 updater.json 看起来正常、客户端却在下载后验签失败；
    // 在构建期直接失败，别把问题留给用户。
    if (!signature) fail(`${artifact.sigPath} 内容为空，拒绝生成 updater.json`);
    const url = `${downloadBase}/${tag}/${encodeURIComponent(artifact.file)}`;
    for (const platform of artifact.platforms) {
      platforms[platform] = { signature, url };
      console.log(`  ${platform}`);
      console.log(`    url: ${url}`);
      console.log(`    sig: ${signature.slice(0, 24)}…`);
    }
  }

  // 合并：保留其它平台已有的条目，只覆盖本次构建的平台
  let merged = platforms;
  if (args.merge) {
    const path = resolve(base, args.merge);
    if (existsSync(path)) {
      const prev = JSON.parse(readFileSync(path, "utf8"));
      merged = { ...(prev.platforms ?? {}), ...platforms };
      console.log(`\n已合并 ${path} 里的 ${Object.keys(prev.platforms ?? {}).length} 个平台条目`);
    }
  }

  // 用户向文案只来自 release-notes.mjs 抽好的 CHANGELOG 小节。以前这里还退回
  // 环境变量（CI 里就是 commit message），等于给开发日志留了道后门；已切断。
  // 缺文件/空内容直接失败，不拿提交标题充数，也不让空说明流到用户面前。
  const notesFile = join(base, "dist", "update-notes.txt");
  let notes;
  try {
    notes = readReleaseNotes(notesFile, { allowEmpty: allowEmptyNotes });
  } catch (error) {
    fail(error.message);
  }

  const manifest = {
    version,
    notes,
    pub_date: new Date().toISOString(),
    platforms: merged,
  };

  mkdirSync(dirname(outPath), { recursive: true });
  writeFileSync(outPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(`\n✅ 已生成 ${outPath}（${Object.keys(merged).length} 个平台）`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
