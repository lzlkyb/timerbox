/**
 * 发布产物路径解析：清单里的平台 key ↔ 磁盘上的安装包位置。
 *
 * ## 为什么需要一个共享模块
 *
 * 生成清单、校验产物、同步 Gitee 三个脚本都要回答同一个问题：
 * 「`darwin-aarch64` 这一条对应的文件在哪」。以前这段逻辑各写一份，
 * 而且都假设 Windows 单平台（写死 `bundle/nsis`）。
 *
 * ## mac 的目录不止一个
 *
 * mac 可以按架构分别构建，也可以打 universal 包，产物分别落在
 * `target/<triple>/release/bundle/macos`。CI 用 universal，本地可能用单架构，
 * 所以这里是候选列表而不是单一值。顺序按「最可能」排。
 */
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";

/** 该平台可能产出安装包的目录（按优先级）。 */
export function bundleCandidates(root, platform) {
  const target = join(root, "src-tauri", "target");
  if (platform.startsWith("windows-")) {
    return [join(target, "release", "bundle", "nsis")];
  }
  if (platform.startsWith("darwin-")) {
    return [
      join(target, "universal-apple-darwin", "release", "bundle", "macos"),
      join(target, "aarch64-apple-darwin", "release", "bundle", "macos"),
      join(target, "x86_64-apple-darwin", "release", "bundle", "macos"),
      join(target, "release", "bundle", "macos"),
    ];
  }
  return [];
}

/**
 * 在候选目录里找指定文件名的产物。
 * 找不到返回 null —— 调用方要自己决定是报错还是跳过。
 */
export function findBundleFile(root, platform, fileName) {
  for (const dir of bundleCandidates(root, platform)) {
    const file = join(dir, fileName);
    if (existsSync(file)) return file;
  }
  return null;
}

/** 列出某平台目录里所有带 `.sig` 的更新包（`.exe` / `.app.tar.gz`）。 */
export function listSignedArtifacts(root, platform) {
  const found = [];
  for (const dir of bundleCandidates(root, platform)) {
    if (!existsSync(dir)) continue;
    for (const file of readdirSync(dir)) {
      const isPackage = platform.startsWith("windows-")
        ? file.endsWith(".exe")
        : file.endsWith(".app.tar.gz");
      if (!isPackage) continue;
      const sig = join(dir, `${file}.sig`);
      if (!existsSync(sig)) continue;
      found.push({ platform, file, path: join(dir, file), sigPath: sig });
    }
    if (found.length) break; // 同一个平台只取首个非空目录，避免重复条目
  }
  return found;
}
