#!/usr/bin/env node
/**
 * 判断一次发布标签要不要带 macOS 版。
 *
 * macOS 版默认不发：`release.mjs` 在打 tag 时把结果写进 tag 的注解正文
 * （包含一行 `macos=true`），CI 的 preflight 读出它，决定要不要跑
 * `release-macos` 打包。之后要单独补发 macOS 不走这里，用 `release-macos`
 * 工作流（workflow_dispatch）。
 *
 * 用法：
 *   node scripts/release-scope.mjs --tag v0.3.2 --github-output
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** tag 注解正文里是否声明了包含 macOS 版。 */
export function tagIncludesMacos(contents) {
  return String(contents ?? "")
    .split(/\r?\n/)
    .some((line) => /^\s*macos\s*=\s*(true|1|yes)\s*$/i.test(line));
}

/**
 * 生成 tag 注解正文。与 `release.mjs` 打 tag 时用的是同一个函数：
 * 两边各拼一份文本，迟早一边写 `macos=true` 一边读 `macos=1`。
 */
export function releaseTagMessage(version, includeMacos) {
  return includeMacos ? `v${version}\n\nmacos=true` : `v${version}`;
}

function argValue(argv, name) {
  const i = argv.indexOf(`--${name}`);
  return i >= 0 ? argv[i + 1] : undefined;
}

function tagContents(tag) {
  try {
    return execFileSync(
      "git",
      ["for-each-ref", `refs/tags/${tag}`, "--format=%(contents)"],
      { encoding: "utf8" },
    );
  } catch {
    return "";
  }
}

function main(argv) {
  const tag = argValue(argv, "tag");
  if (!tag) {
    console.error("缺少 --tag（例如 --tag v0.3.2）");
    return 1;
  }
  // --force：手动补发 macOS 时用（gh workflow run build.yml --ref vX.Y.Z -f macos=true）
  const force = /^(true|1|yes)$/i.test(String(argValue(argv, "force") ?? ""));
  const mac = tagIncludesMacos(tagContents(tag)) || force;
  if (argv.includes("--github-output")) {
    const out = process.env.GITHUB_OUTPUT;
    if (out) fs.appendFileSync(out, `mac=${mac}\n`, "utf8");
  }
  console.log(`tag ${tag}：${mac ? "包含" : "不包含"} macOS 版（mac=${mac}）`);
  return 0;
}

const direct =
  process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (direct) process.exit(main(process.argv.slice(2)));
