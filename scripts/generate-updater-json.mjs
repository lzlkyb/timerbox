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
 * ## 为什么要支持合并
 *
 * 多平台在不同 CI job 里构建，各自只看得到自己的产物。若后跑的 job 直接覆写，
 * 先跑那个平台的条目就没了——那个平台的用户会**静默**失去自动更新。
 * 用 `--merge` 先读已有 json 的 platforms 再叠加本平台条目。
 *
 * 用法：
 *   node scripts/generate-updater-json.mjs                    # 自动探测平台
 *   node scripts/generate-updater-json.mjs --merge <file>     # 合并进已有清单
 */
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bundleDir = join(root, "src-tauri", "target", "release", "bundle");
const outPath = join(root, "dist", "updater.json");

const [owner, repo] = (
  process.env.GITHUB_REPOSITORY ||
  `${process.env.TIMERBOX_OWNER || "lzlkyb"}/${process.env.TIMERBOX_REPO || "timerbox"}`
).split("/");

/** 下载基线：CI 可用镜像变量覆盖（国内加速） */
const downloadBase =
  process.env.UPDATER_DOWNLOAD_BASE ||
  `https://github.com/${owner}/${repo}/releases/download`;

/** 版本号从 tauri.conf.json 读，那里是打包真正用的值 */
function readVersion() {
  const conf = JSON.parse(
    readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"),
  );
  return conf.version;
}

/**
 * 探测本次构建产物。
 * 返回 [{ platform, file, sigFile }] 或空数组。
 */
function detectArtifacts() {
  const found = [];
  if (!existsSync(bundleDir)) {
    console.error(`❌ 找不到构建产物目录：${bundleDir}`);
    console.error("   请先运行 tauri build");
    return found;
  }

  // ---- Windows NSIS ----
  const nsisDir = join(bundleDir, "nsis");
  if (existsSync(nsisDir)) {
    // 只看带签名文件的 exe：没有 .sig 说明没开 createUpdaterArtifacts
    const files = readdirSync(nsisDir).filter((f) => f.endsWith(".exe"));
    for (const file of files) {
      const sig = `${file}.sig`;
      if (existsSync(join(nsisDir, sig))) {
        found.push({
          platform: "windows-x86_64",
          exe: file,
          sigFile: join(nsisDir, sig),
          target: "windows-x86_64",
        });
        break; // 一个平台只需一份
      }
    }
  }

  // ---- macOS app.tar.gz ----
  const macDir = join(bundleDir, "macos");
  if (existsSync(macDir)) {
    const archives = readdirSync(macDir).filter((f) => f.endsWith(".app.tar.gz"));
    for (const file of archives) {
      const sig = `${file}.sig`;
      if (existsSync(join(macDir, sig))) {
        // Apple Silicon / Intel 由 CI 的 runner 架构决定，这里按构建机判断
        const platform =
          process.arch === "arm64" ? "darwin-aarch64" : "darwin-x86_64";
        found.push({
          platform,
          exe: file,
          sigFile: join(macDir, sig),
          target: platform,
        });
      }
    }
  }

  return found;
}

function main() {
  const mergeIdx = process.argv.indexOf("--merge");
  const mergePath = mergeIdx > -1 ? resolve(process.argv[mergeIdx + 1]) : null;

  const version = readVersion();
  const artifacts = detectArtifacts();

  if (artifacts.length === 0) {
    console.error("❌ 没有找到任何带签名的构建产物。");
    console.error("   检查 tauri.conf.json 里 bundle.createUpdaterArtifacts 是否为 true，");
    console.error("   以及构建时是否设置了 TAURI_SIGNING_PRIVATE_KEY。");
    process.exit(1);
  }

  const tag = `v${version}`;
  const platforms = {};

  for (const a of artifacts) {
    const signature = readFileSync(a.sigFile, "utf8").trim();
    // 空签名会让 updater.json 看起来正常、客户端却在下载后验签失败；
    // 在构建期直接失败，别把问题留给用户。
    if (!signature) {
      console.error(`❌ ${a.sigFile} 内容为空，拒绝生成 updater.json`);
      process.exit(1);
    }
    const url = `${downloadBase}/${tag}/${encodeURIComponent(a.exe)}`;
    platforms[a.platform] = { signature, url };
    console.log(`  ${a.platform}`);
    console.log(`    url: ${url}`);
    console.log(`    sig: ${signature.slice(0, 24)}…`);
  }

  // 合并：保留其它平台已有的条目，只覆盖本次构建的平台
  let merged = platforms;
  if (mergePath && existsSync(mergePath)) {
    const prev = JSON.parse(readFileSync(mergePath, "utf8"));
    merged = { ...(prev.platforms ?? {}), ...platforms };
    console.log(`\n已合并 ${mergePath} 里的 ${Object.keys(prev.platforms ?? {}).length} 个平台条目`);
  }

  // 用户向文案只来自 release-notes.mjs 抽好的 CHANGELOG 小节。以前这里还退回
  // 环境变量（CI 里就是 commit message），等于给开发日志留了道后门；已切断。
  // 真缺了宁可留空（客户端显示「本次更新暂无说明」），也不拿提交标题充数。
  const notesFile = join(root, "dist", "update-notes.txt");
  const notes = existsSync(notesFile) ? readFileSync(notesFile, "utf8").trim() : "";
  if (!notes) {
    console.warn("⚠️ 没有 dist/update-notes.txt，清单里的说明会为空。先跑 release-notes.mjs。");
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

main();