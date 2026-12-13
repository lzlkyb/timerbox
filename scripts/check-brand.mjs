#!/usr/bin/env node
// 品牌资源守卫：确认「安装包和安装器上没有一处不是我们自己的标」这件事没有回退。
//
// 为什么需要它：Tauri 的 NSIS 配置是「不写就等于没有」。谁把 tauri.conf.json 里那几行
// 删掉或改错，构建照样成功，只是安装器悄悄退回 NSIS 自带图标与英文向导 —— 没有报错，
// 只有用户看到才发现的错。这里把「必须有」的东西逐条钉死。
//
//   node scripts/check-brand.mjs        检查并报告
//   （pre-push 第 2 项会调用它）
//
// 单测见 check-brand.test.mjs，注入假的文件系统来验证「该报的会报」。

import { readFileSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

/** 应用图标：尺寸写错时 Windows 会挑一个缩得很糊的，所以逐个钉住。 */
const PNG_EXPECT = [
  ["src-tauri/icons/32x32.png", 32],
  ["src-tauri/icons/128x128.png", 128],
  ["src-tauri/icons/128x128@2x.png", 256],
  ["src-tauri/icons/icon.png", 512],
  // mac 托盘模板图：必须是 32×32 单色，尺寸不对菜单栏里会糊成一团
  ["src-tauri/icons/tray-template.png", 32],
];

/** .ico 必须含这几档：16 是任务栏/标题栏，32 是桌面，48 是控制面板，256 是大图标视图。 */
const ICO_REQUIRED = [16, 32, 48, 256];

/** NSIS 安装器用的四张图：尺寸是 MUI 的硬约定。 */
const BMP_EXPECT = [
  ["src-tauri/icons/nsis-sidebar.bmp", 164, 314],
  ["src-tauri/icons/nsis-header.bmp", 150, 57],
];

/** 模板自带的第三方 logo：出现即说明又被拷回来过。 */
const FORBIDDEN = ["public/tauri.svg", "public/vite.svg", "src/assets/react.svg"];

/** 网页端与桌面端必须同一个标 —— 这两份是最容易分叉的。 */
const BRAND_PAIR = ["public/timerbox.svg", "cloud/assets/timerbox.svg"];

export function pngSize(buf) {
  if (buf.readUInt32BE(0) !== 0x89504e47) throw new Error("不是 PNG");
  return { w: buf.readUInt32BE(16), h: buf.readUInt32BE(20) };
}

export function bmpInfo(buf) {
  if (buf.toString("ascii", 0, 2) !== "BM") throw new Error("不是 BMP");
  return { w: buf.readInt32LE(18), h: Math.abs(buf.readInt32LE(22)), bpp: buf.readUInt16LE(28) };
}

export function icoSizes(buf) {
  const count = buf.readUInt16LE(4);
  const sizes = [];
  for (let i = 0; i < count; i++) {
    const off = 6 + i * 16;
    const w = buf[off] || 256;
    sizes.push(w);
  }
  return sizes;
}

/** 从品牌标里取出「回环 T」的路径，用来校验安装器美术稿没跟着换。 */
function loopPath(svg) {
  const m = /d="(M23 19[^"]*)"/.exec(svg);
  return m ? m[1] : null;
}

/**
 * 纯逻辑检查。`io` 注入文件系统，单测才能造出「缺这少那」的仓库。
 * 返回问题列表，空数组表示全部通过。
 */
export function checkBrand(conf, io) {
  const issues = [];
  const need = (path, why) => {
    if (!io.exists(path)) issues.push(`缺少 ${path}（${why}）`);
    return io.exists(path);
  };

  // 1. 应用图标
  for (const [path, size] of PNG_EXPECT) {
    if (!need(path, "应用图标")) continue;
    const { w, h } = pngSize(io.buffer(path));
    if (w !== size || h !== size) issues.push(`${path} 是 ${w}x${h}，应为 ${size}x${size}`);
  }
  if (need("src-tauri/icons/icon.ico", "exe 与安装包的文件图标")) {
    const sizes = icoSizes(io.buffer("src-tauri/icons/icon.ico"));
    const missing = ICO_REQUIRED.filter((s) => !sizes.includes(s));
    if (missing.length) {
      issues.push(`icon.ico 缺少 ${missing.join("/")} 像素档（现有 ${sizes.join("/")}）`);
    }
  }

  // 2. 安装器位图
  for (const [path, w, h] of BMP_EXPECT) {
    if (!need(path, "安装器向导图")) continue;
    const info = bmpInfo(io.buffer(path));
    if (info.w !== w || info.h !== h || info.bpp !== 24) {
      issues.push(`${path} 是 ${info.w}x${info.h} ${info.bpp}bpp，应为 ${w}x${h} 24bpp（NSIS 不认 alpha）`);
    }
  }

  // 3. tauri.conf.json 的 binding
  const bundle = conf.bundle ?? {};
  for (const key of ["publisher", "copyright", "homepage"]) {
    if (!bundle[key]) {
      issues.push(`bundle.${key} 为空：控制面板/安装包属性里会显示空字段`);
    }
  }
  const nsis = bundle.windows?.nsis ?? {};
  const ICONS = ["installerIcon", "uninstallerIcon"];
  for (const key of ICONS) {
    if (!nsis[key]) {
      issues.push(
        key === "uninstallerIcon"
          ? "bundle.windows.nsis.uninstallerIcon 未配：卸载器会退回 NSIS 自带的蓝色卸载图标"
          : "bundle.windows.nsis.installerIcon 未配",
      );
    } else if (nsis[key] !== nsis[ICONS[0]]) {
      issues.push(`${key} (${nsis[key]}) 与 installerIcon (${nsis[ICONS[0]]}) 不是同一个文件`);
    }
  }
  for (const key of ["headerImage", "uninstallerHeaderImage", "sidebarImage", "installerHooks"]) {
    if (!nsis[key]) {
      issues.push(`bundle.windows.nsis.${key} 未配：安装向导会缺一块品牌图或钩子`);
      continue;
    }
    need(join("src-tauri", nsis[key].replace(/^\.\//, "")), `nsis.${key}`);
  }
  const langs = nsis.languages ?? [];
  if (!langs.includes("SimpChinese")) {
    issues.push(`bundle.windows.nsis.languages 没有 SimpChinese（现有 ${JSON.stringify(langs)}）：中文系统会看到英文向导`);
  }
  for (const key of ["installerIcon", ...ICONS.slice(1)]) {
    if (nsis[key]) need(join("src-tauri", nsis[key]), `nsis.${key}`);
  }

  // 4. bundle.icon 清单
  const icons = bundle.icon ?? [];
  for (const path of ["icons/icon.ico", "icons/icon.icns", "icons/32x32.png"]) {
    if (!icons.includes(path)) issues.push(`bundle.icon 缺 ${path}：${path.endsWith(".ico") ? "Windows" : "macOS/窗口"} 图标会退回默认`);
  }

  // 5. 安装器美术稿必须跟着品牌标走
  const brand = io.exists("public/timerbox.svg") ? io.text("public/timerbox.svg") : "";
  const canonical = loopPath(brand);
  if (!canonical) {
    issues.push("public/timerbox.svg 里找不到回环 T 的路径，品牌标被改过？");
  } else {
    for (const art of ["src-tauri/icons/nsis-art/sidebar.svg", "src-tauri/icons/nsis-art/header.svg"]) {
      if (!need(art, "安装器美术稿源")) continue;
      if (loopPath(io.text(art)) !== canonical) {
        issues.push(`${art} 的回环 T 路径与 public/timerbox.svg 不一致：换标后要同步美术稿并重跑 gen-installer-art`);
      }
    }
  }

  // 6. 网页端与桌面端同一个标
  if (need(BRAND_PAIR[0], "桌面端品牌标") && need(BRAND_PAIR[1], "网页端 favicon")) {
    if (io.text(BRAND_PAIR[0]) !== io.text(BRAND_PAIR[1])) {
      issues.push(`${BRAND_PAIR[0]} 与 ${BRAND_PAIR[1]} 内容不一致：两端的标必须同一份`);
    }
  }
  if (io.exists("index.html") && !io.text("index.html").includes("/timerbox.svg")) {
    issues.push("index.html 没有引用 /timerbox.svg：开发时的浏览器标签会没有标");
  }
  if (io.exists("cloud/templates/base.html") && !io.text("cloud/templates/base.html").includes("/favicon.svg")) {
    issues.push("cloud/templates/base.html 没有引用 /favicon.svg");
  }

  // 7. 模板 logo 黑名单
  for (const path of FORBIDDEN) {
    if (io.exists(path)) issues.push(`${path} 是模板自带的第三方 logo，应删除`);
  }

  return issues;
}

function main() {
  const conf = JSON.parse(readFileSync(join(ROOT, "src-tauri/tauri.conf.json"), "utf8"));
  const issues = checkBrand(conf, {
    exists: (p) => existsSync(join(ROOT, p)),
    buffer: (p) => readFileSync(join(ROOT, p)),
    text: (p) => readFileSync(join(ROOT, p), "utf8"),
  });
  if (issues.length) {
    console.error(`❌ 品牌资源有问题（${issues.length} 处）：`);
    for (const issue of issues) console.error(`   · ${issue}`);
    process.exit(1);
  }
  console.log("✅ 品牌资源齐全：图标 5 档、ico 4 档、安装器 4 张图、双语向导、两端同一个标");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
