#!/usr/bin/env node
/**
 * 把一次发布同步到 Gitee 镜像，并产出 `updater-gitee.json`。
 *
 * ## 为什么需要它
 *
 * 客户端配了两条清单地址：GitHub 与 Gitee。Gitee 那条（`raw/releases/latest/updater-gitee.json`）
 * 之前**没有任何东西产出它** —— 客户端每次检查都要白等一轮 404。这个脚本就是那个生产者。
 *
 * ## 关键约束：清单里的签名必须对应同一份字节
 *
 * 签名是 minisign over 安装包的**字节**。所以 Gitee 上的安装包必须与 GitHub Release 上的
 * 是同一个文件，`signature` 直接沿用 `updater.json` 里的那一串。若两边各自重新构建，
 * 字节不同、签名不同，用户从不同源下到的包也就不一样 —— 虽然都能验过，但缓存 id 会分叉。
 *
 * ## 清单地址形状
 *
 * 客户端硬编码的是 `https://gitee.com/lzul/timerbox/raw/releases/latest/updater-gitee.json`，
 * 即：分支 `releases`、路径 `latest/updater-gitee.json`。Gitee 的 `raw` 只认「分支+路径」，
 * 不认 release 资产，所以清单必须落在那个分支上。
 *
 * ## 用法
 *
 *   node scripts/publish-gitee.mjs             # 只生成本地 dist/updater-gitee.json
 *   GITEE_TOKEN=xxx node scripts/publish-gitee.mjs --push
 *
 * `--push` 会做三件事：确保 release 存在 → 上传安装包 → upsert 分支上的清单文件。
 * 失败不会静默：任何一步非 2xx 都打印响应并退出 1。
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { findBundleFile } from "./release-paths.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const conf = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const version = conf.version;
const tag = `v${version}`;

const OWNER = process.env.GITEE_OWNER || "lzul";
const REPO = process.env.GITEE_REPO || "timerbox";
/** 清单落在哪个分支、哪个路径 —— 必须与 tauri.conf.json / sources.rs 里的地址一致 */
const MANIFEST_BRANCH = "releases";
const MANIFEST_PATH = "latest/updater-gitee.json";
/** 策略与清单同目录：客户端用 `manifestUrl.join("update-policy.json")` 推导 */
const POLICY_PATH = "latest/update-policy.json";
const POLICY_SIG_PATH = "latest/update-policy.json.sig";

const API = `https://gitee.com/api/v5/repos/${OWNER}/${REPO}`;
const downloadBase = `https://gitee.com/${OWNER}/${REPO}/releases/download`;

const push = process.argv.includes("--push");
const token = process.env.GITEE_TOKEN || "";

function die(msg) {
  console.error(`❌ ${msg}`);
  process.exit(1);
}

/** 统一的 API 调用：非 2xx 直接打印响应体，避免「失败了但没人知道」 */
async function api(path, { method = "GET", body, form, allow404 = false } = {}) {
  const url = new URL(`${API}${path}`);
  const init = { method, headers: {} };
  if (form) {
    init.body = form;
  } else if (body !== undefined) {
    url.searchParams.set("access_token", token);
    init.headers["content-type"] = "application/json";
    init.body = JSON.stringify(body);
  } else {
    url.searchParams.set("access_token", token);
  }
  // 大文件上传必须放宽超时。undici 的默认 headersTimeout 是 **300 秒**，
  // 而 `AbortSignal.timeout()` 只能让它**更早**中止、不能延长 —— 实测过：
  // 给内置 fetch 传 signal=600s，服务端拖 2 秒照样正常返回，说明 signal 与
  // headersTimeout 是两条独立的线，后者更早触发就以它为准。
  // 0.2.3 实测：11.6 MB 的 mac 包从 03:38:22 传到 03:43:27 整 305 秒后报
  // `fetch failed`；Windows 包只有 4.6 MB，所以前三个版本从没踩到。
  // 真正起作用的是文件顶部那个 setGlobalDispatcher（已验证能接管内置 fetch）。
  const res = await fetch(url, init);
  const text = await res.text();
  // 404 在「先查有没有」的场景是正常结果，不该当成失败
  if (allow404 && res.status === 404) return null;
  if (!res.ok) {
    die(`${method} ${path} → ${res.status}\n${text.slice(0, 500)}`);
  }
  return text ? JSON.parse(text) : null;
}

/** 读 CI 产出的 updater.json：它是版本/签名的唯一真相 */
function readGithubManifest() {
  const path = join(root, "dist", "updater.json");
  if (!existsSync(path)) {
    die(`找不到 ${path}：先跑 scripts/generate-updater-json.mjs（CI 里在 tauri build 之后）`);
  }
  return JSON.parse(readFileSync(path, "utf8"));
}

function readPolicy() {
  const file = join(root, "dist", "update-policy.json");
  const sig = `${file}.sig`;
  if (!existsSync(file)) die(`找不到 ${file}：先跑 scripts/generate-update-policy.mjs`);
  if (!existsSync(sig)) die(`找不到 ${sig}：策略必须带签名才能发布`);
  const body = readFileSync(file, "utf8");
  const signature = readFileSync(sig, "utf8").trim();
  if (!signature) die(`${sig} 内容为空`);
  return { file, sig, signature };
}

/**
 * 从 GitHub 清单推导镜像清单与待上传附件。
 *
 * 0.2.3 踩过的坑：两个 darwin 架构共用同一个 universal 包，原来的数组 push
 * 会把包和 sig 各记两次；附件快照又在循环外只取一次，于是同一个文件真的
 * 上传了两遍（Gitee release 里 TimerBox.app.tar.gz 出现两份）。
 */
export function buildGiteePlan(gh, rootDir) {
  const platforms = {};
  // 两个 darwin 架构共用一份 universal 包：按路径去重，平台清单照旧两条。
  const uploads = new Set();
  for (const [platform, entry] of Object.entries(gh.platforms || {})) {
    if (!entry?.signature) throw new Error(`${platform} 条目缺签名`);
    const fileName = decodeURIComponent(basename(entry.url));
    const installer = findBundleFile(rootDir, platform, fileName);
    if (!installer) throw new Error(`找不到 ${platform} 的安装包 ${fileName}（先构建该平台）`);
    const sig = `${installer}.sig`;
    if (!existsSync(sig)) throw new Error(`找不到签名文件 ${sig}`);
    platforms[platform] = {
      // 同一个文件、同一串签名 —— 见文件头「签名必须对应同一份字节」
      signature: entry.signature,
      url: `${downloadBase}/${tag}/${encodeURIComponent(fileName)}`,
    };
    uploads.add(installer);
    uploads.add(sig);
    console.log(`  ${platform}: ${fileName}`);
  }
  if (!uploads.size) throw new Error("主清单里没有任何平台条目");
  return { platforms, uploads: [...uploads] };
}

async function main() {
  const gh = readGithubManifest();
  const policy = readPolicy();
  if (gh.version !== version) {
    die(`清单版本 ${gh.version} 与 tauri.conf.json 的 ${version} 不一致`);
  }

  // 主清单里有几个平台，镜像就同步几个。只搬 Windows 会让 mac 用户在国内
  // 只能走 GitHub —— 那正是这条镜像存在的原因。
  const { platforms, uploads } = buildGiteePlan(gh, root);

  const giteeManifest = {
    version: gh.version,
    notes: gh.notes || `TimerBox ${gh.version}`,
    pub_date: gh.pub_date || new Date().toISOString(),
    platforms,
  };

  const out = join(root, "dist", "updater-gitee.json");
  writeFileSync(out, `${JSON.stringify(giteeManifest, null, 2)}\n`, "utf8");
  console.log(`✅ 已生成 ${out}（${Object.keys(platforms).length} 个平台）`);

  if (!push) {
    console.log("\n（未加 --push，仅生成文件）");
    return;
  }
  if (!token) die("--push 需要 GITEE_TOKEN 环境变量");
  await relaxUploadTimeout();
  return pushAll({ files: uploads, manifestPath: out, policy });
}

/**
 * 放宽上传超时。**只在 --push 时调用**，且用动态 import。
 *
 * 两个理由：
 * 1. undici 默认 headersTimeout 是 300 秒。0.2.3 实测：11.6 MB 的 mac 包从
 *    03:38:22 传到 03:43:27 整 305 秒后报 `fetch failed`；Windows 包只有
 *    4.6 MB，所以前三个版本从没踩到。
 * 2. `AbortSignal.timeout()` 延长不了它 —— 只能让请求更早中止，和 headersTimeout
 *    是两条独立的线。实测：给内置 fetch 传 signal=600s，服务端拖 2 秒照样返回。
 *    真正有效的是换掉全局 dispatcher（已验证能接管内置 fetch）。
 *
 * 动态 import 是因为 publish job 只跑 `node scripts/*.mjs`、从不 `npm ci`：
 * 那里只需要生成清单，不该为了一个只在镜像 job 用到的包把依赖树搬进去。
 * 顶部静态 import 会让那个 job 在 ERR_MODULE_NOT_FOUND 上直接死（0.2.3 踩过）。
 */
async function relaxUploadTimeout() {
  let undici;
  try {
    undici = await import("undici");
  } catch {
    die(
      "上传大文件需要 undici（放宽 headersTimeout）：先在仓库根目录跑 npm ci。\n" +
        "  不加 --push 时不需要它。",
    );
  }
  undici.setGlobalDispatcher(
    new undici.Agent({ headersTimeout: 900_000, bodyTimeout: 900_000 }),
  );
}

async function pushAll({ files, manifestPath, policy }) {
  // 1. release 是否已存在
  const releases = await api("/releases", { method: "GET" });
  let release = (releases || []).find((r) => r.tag_name === tag);
  if (release) {
    console.log(`已有 Release ${tag}（id=${release.id}）`);
  } else {
    release = await api("/releases", {
      method: "POST",
      body: {
        tag_name: tag,
        name: tag,
        body: `TimerBox ${version}`,
        // Gitee 的建 release 接口强制要求 target_commitish（GitHub 那边是可选的）。
        // 不能写死 master：镜像 job 与本地 Gitee 推送并行时，Gitee 的 master 可能还停在
        // 上一版提交，用它建 release 会让新标签指向旧提交（0.9.0 踩过，标签被 Gitee
        // 自动创建成上一版 commit）。固定用本次发布提交，两个远端进度无关。
        target_commitish:
          process.env.GITEE_BRANCH ||
          process.env.GITHUB_SHA ||
          execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim(),
      },
    });
    console.log(`✅ 已创建 Release ${tag}（id=${release.id}）`);
  }

  // 2. 上传安装包（已存在同名附件就跳过，脚本可重复跑）
  const assets = await api(`/releases/${release.id}/attach_files`, { method: "GET" });
  // 快照只取一次不够：mac 包一次上传要三分钟，这期间 Gitee 的列表接口未必
  // 已经把它列出来。上传成功后立刻记进集合，同一轮里就不会再撞第二次。
  const uploaded = new Set((assets || []).map((asset) => asset.name));
  // 附件分别判断：只上传了包或 sig 时重跑必须补齐另一份。
  for (const file of files) {
    const name = basename(file);
    if (uploaded.has(name)) continue;
    if (!existsSync(file)) die(`找不到附件 ${file}`);
    const bytes = readFileSync(file);
    const form = new FormData();
    form.set("access_token", token);
    form.set("file", new Blob([bytes]), name);
    await api(`/releases/${release.id}/attach_files`, { method: "POST", form });
    uploaded.add(name);
    console.log(`已上传 ${name}（${(bytes.length / 1024 / 1024).toFixed(1)} MB）`);
  }

  // 3. 分支上的文件：先确保分支存在，再逐个 upsert。
  // 策略必须和清单同批更新：只换清单会让客户端读到上一版的强制范围。
  await ensureBranch();
  await upsertContent(MANIFEST_PATH, readFileSync(manifestPath), `chore(release): ${tag} 更新清单`);
  await upsertContent(POLICY_PATH, readFileSync(policy.file), `chore(release): ${tag} 更新策略`);
  await upsertContent(
    POLICY_SIG_PATH,
    Buffer.from(`${policy.signature}\n`, "utf8"),
    `chore(release): ${tag} 更新策略签名`,
  );

  console.log(`\n清单地址：https://gitee.com/${OWNER}/${REPO}/raw/${MANIFEST_BRANCH}/${MANIFEST_PATH}`);
  console.log(`策略地址：https://gitee.com/${OWNER}/${REPO}/raw/${MANIFEST_BRANCH}/${POLICY_PATH}`);
}

async function upsertContent(remotePath, bytes, message) {
  const existing = await api(`/contents/${remotePath}?ref=${MANIFEST_BRANCH}`, {
    method: "GET",
    allow404: true,
  });
  const body = {
    access_token: token,
    content: bytes.toString("base64"),
    message,
    branch: MANIFEST_BRANCH,
  };
  if (existing?.sha) {
    await api(`/contents/${remotePath}`, { method: "PUT", body: { ...body, sha: existing.sha } });
    console.log(`✅ 已更新 ${MANIFEST_BRANCH}:${remotePath}`);
  } else {
    await api(`/contents/${remotePath}`, { method: "POST", body });
    console.log(`✅ 已创建 ${MANIFEST_BRANCH}:${remotePath}`);
  }
}

async function ensureBranch() {
  const branches = await api("/branches", { method: "GET" });
  if ((branches || []).some((b) => b.name === MANIFEST_BRANCH)) return;
  await api("/branches", {
    method: "POST",
    body: { refs: "master", branch_name: MANIFEST_BRANCH },
  });
  console.log(`✅ 已创建分支 ${MANIFEST_BRANCH}`);
}

// 只在被直接执行时跑 main；被测试 import 时只暴露 buildGiteePlan。
// 没有这道守卫，测试一 import 就会去读 dist/updater.json 并 die。
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main()?.catch((error) => die(error.message));
}
