#!/usr/bin/env node
/** 发布前离线门禁：版本、平台、安装包、签名、镜像地址和策略语义必须自洽。 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { compareVersions, parseVersion } from "./generate-update-policy.mjs";

export function validateArtifacts(root, { tag } = {}) {
  const problems = [];
  const readJson = (file) => {
    try { return JSON.parse(fs.readFileSync(file, "utf8")); }
    catch (error) { problems.push(`${file}: ${error.message}`); return null; }
  };
  const nonEmpty = (file) => {
    try {
      const value = fs.readFileSync(file, "utf8").trim();
      if (!value) problems.push(`${file}: 内容为空`);
      return value;
    } catch (error) { problems.push(`${file}: ${error.message}`); return null; }
  };
  const conf = readJson(path.join(root, "src-tauri", "tauri.conf.json"));
  const updater = readJson(path.join(root, "dist", "updater.json"));
  const mirror = readJson(path.join(root, "dist", "updater-gitee.json"));
  const policyFile = path.join(root, "dist", "update-policy.json");
  const policy = readJson(policyFile);
  const version = conf?.version;
  if (!parseVersion(version)) problems.push("tauri.conf.json 版本号非法");
  if (tag && tag !== `v${version}`) {
    problems.push("发布标签与应用版本不一致");
  }
  for (const [label, manifest] of [["GitHub", updater], ["Gitee", mirror]]) {
    if (!manifest) continue;
    if (manifest.version !== version) problems.push(`${label} 清单版本不一致`);
    if (!manifest.platforms?.["windows-x86_64"]) problems.push(`${label} 缺少 windows-x86_64`);
    for (const [platform, entry] of Object.entries(manifest.platforms || {})) {
      if (typeof entry?.signature !== "string" || !entry.signature.trim()) {
        problems.push(`${label} ${platform} 签名为空`);
      }
      try {
        const url = new URL(entry.url);
        if (url.protocol !== "https:") problems.push(`${label} 下载地址不是 HTTPS`);
        const file = decodeURIComponent(path.posix.basename(url.pathname));
        if (/[\\/]/.test(file)) throw new Error("包名不能包含路径分隔符");
        if (!url.pathname.includes(`/v${version}/`)) problems.push(`${label} 下载 URL 版本不一致`);
        const dir = platform.startsWith("windows-") ? "nsis" : "macos";
        const installer = path.join(root, "src-tauri", "target", "release", "bundle", dir, file);
        if (!fs.existsSync(installer) || fs.statSync(installer).size === 0) {
          problems.push(`${label} 找不到非空安装包: ${file}`);
        }
        const sig = nonEmpty(`${installer}.sig`);
        if (sig && sig !== entry.signature) problems.push(`${label} ${platform} 清单与安装包签名不一致`);
        if (label === "Gitee") {
          if (url.hostname !== "gitee.com") problems.push("镜像地址必须指向 Gitee");
          if (entry.signature !== updater?.platforms?.[platform]?.signature) {
            problems.push("镜像与主清单签名不一致");
          }
        }
      } catch (error) { problems.push(`${label} ${platform} URL 非法: ${error.message}`); }
    }
  }
  if (policy) {
    if (policy.schema !== 1) problems.push("策略 schema 必须为 1");
    if (policy.latestVersion !== version) problems.push("策略 latestVersion 与应用版本不一致");
    if (!parseVersion(policy.minSupportedVersion) ||
        compareVersions(policy.minSupportedVersion, policy.latestVersion) > 0) {
      problems.push("策略最低版本非法或高于最新版本");
    }
    if (typeof policy.enforced !== "boolean") problems.push("策略 enforced 必须是布尔值");
    const updated = Date.parse(policy.updatedAt);
    const expires = Date.parse(policy.expiresAt);
    const grace = Date.parse(policy.graceUntil);
    if (![updated, expires, grace].every(Number.isFinite) || expires <= updated || grace < updated || expires < grace) {
      problems.push("策略时间非法或顺序不正确");
    }
    nonEmpty(`${policyFile}.sig`);
  }
  return problems;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
  const problems = validateArtifacts(root, {
    tag: process.env.GITHUB_REF_TYPE === "tag" ? process.env.GITHUB_REF_NAME : undefined,
  });
  if (problems.length) {
    console.error(`更新产物校验失败：\n${problems.map((p) => `  - ${p}`).join("\n")}`);
    process.exit(1);
  }
  console.log("更新产物校验通过：主清单/镜像清单/策略/安装包/签名齐全且自洽");
}
