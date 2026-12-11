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
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const conf = JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8"));
const version = conf.version;
const tag = `v${version}`;

const OWNER = process.env.GITEE_OWNER || "lzul";
const REPO = process.env.GITEE_REPO || "timerbox";
/** 清单落在哪个分支、哪个路径 —— 必须与 tauri.conf.json / sources.rs 里的地址一致 */
const MANIFEST_BRANCH = "releases";
const MANIFEST_PATH = "latest/updater-gitee.json";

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

function main() {
  const gh = readGithubManifest();
  if (gh.version !== version) {
    die(`清单版本 ${gh.version} 与 tauri.conf.json 的 ${version} 不一致`);
  }
  const entry = gh.platforms?.["windows-x86_64"];
  if (!entry) die("清单里没有 windows-x86_64 条目");

  const fileName = decodeURIComponent(basename(entry.url));
  const installer = join(root, "src-tauri", "target", "release", "bundle", "nsis", fileName);
  if (!existsSync(installer)) die(`找不到安装包 ${installer}`);

  const giteeManifest = {
    version: gh.version,
    notes: gh.notes || `TimerBox ${gh.version}`,
    pub_date: gh.pub_date || new Date().toISOString(),
    platforms: {
      "windows-x86_64": {
        // 同一个文件、同一串签名 —— 见文件头「签名必须对应同一份字节」
        signature: entry.signature,
        url: `${downloadBase}/${tag}/${encodeURIComponent(fileName)}`,
      },
    },
  };

  const out = join(root, "dist", "updater-gitee.json");
  writeFileSync(out, `${JSON.stringify(giteeManifest, null, 2)}\n`, "utf8");
  console.log(`✅ 已生成 ${out}`);
  console.log(`   url: ${giteeManifest.platforms["windows-x86_64"].url}`);

  if (!push) {
    console.log("\n（未加 --push，仅生成文件）");
    return;
  }
  if (!token) die("--push 需要 GITEE_TOKEN 环境变量");
  return pushAll({ installer, fileName, manifestPath: out });
}

async function pushAll({ installer, fileName, manifestPath }) {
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
        // Gitee 的建 release 接口强制要求 target_commitish（GitHub 那边是可选的）
        target_commitish: process.env.GITEE_BRANCH || "master",
      },
    });
    console.log(`✅ 已创建 Release ${tag}（id=${release.id}）`);
  }

  // 2. 上传安装包（已存在同名附件就跳过，脚本可重复跑）
  const assets = await api(`/releases/${release.id}/attach_files`, { method: "GET" });
  const uploaded = (assets || []).some((a) => a.name === fileName || a.name === `${fileName}.sig`);
  if (uploaded) {
    console.log(`已存在附件 ${fileName}，跳过上传`);
  } else {
    const sigPath = `${installer}.sig`;
    for (const file of [installer, sigPath]) {
      if (!existsSync(file)) die(`找不到附件 ${file}`);
      const form = new FormData();
      form.set("access_token", token);
      form.set("file", new Blob([readFileSync(file)]), basename(file));
      const res = await fetch(`${API}/releases/${release.id}/attach_files`, {
        method: "POST",
        body: form,
      });
      const text = await res.text();
      if (!res.ok) die(`上传 ${basename(file)} 失败：${res.status}\n${text.slice(0, 400)}`);
      console.log(`✅ 已上传 ${basename(file)}`);
    }
  }

  // 3. 分支上的清单文件：先确保分支存在，再 upsert
  await ensureBranch();
  const existing = await api(`/contents/${MANIFEST_PATH}?ref=${MANIFEST_BRANCH}`, {
    method: "GET",
    allow404: true,
  });
  const body = {
    access_token: token,
    content: readFileSync(manifestPath).toString("base64"),
    message: `chore(release): ${tag} 更新清单`,
    branch: MANIFEST_BRANCH,
  };
  if (existing?.sha) {
    await api(`/contents/${MANIFEST_PATH}`, { method: "PUT", body: { ...body, sha: existing.sha } });
    console.log(`✅ 已更新 ${MANIFEST_BRANCH}:${MANIFEST_PATH}`);
  } else {
    await api(`/contents/${MANIFEST_PATH}`, { method: "POST", body });
    console.log(`✅ 已创建 ${MANIFEST_BRANCH}:${MANIFEST_PATH}`);
  }

  console.log(`\n清单地址：https://gitee.com/${OWNER}/${REPO}/raw/${MANIFEST_BRANCH}/${MANIFEST_PATH}`);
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

main();
