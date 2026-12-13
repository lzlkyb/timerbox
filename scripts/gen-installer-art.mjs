#!/usr/bin/env node
// 把 src-tauri/icons/nsis-art/*.svg 转成 NSIS 安装器要的 24bpp BMP。
//
// 为什么自己转：NSIS 的 MUI 只吃 BMP（24bpp 无 alpha），而仓库里没有引入任何
// 图像库。这里用无头 Edge 按精确尺寸截一张 PNG，再手写 BMP 头把像素倒着写出去——
// 比为了两张小图装 sharp/canvas 划算，且生成物可复现（源是提交进仓库的 SVG）。
//
//   node scripts/gen-installer-art.mjs           生成两张 BMP
//   node scripts/gen-installer-art.mjs --check   只校验现有 BMP 的尺寸/位深
//
// 换 logo 时的正确流程：改 nsis-art/*.svg → 跑本脚本 → 提交 BMP 与 SVG 一起。

import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inflateSync } from "node:zlib";

const EDGE_CANDIDATES = [
  process.env.TIMERBOX_BROWSER,
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
].filter(Boolean);

/** 要生成的两张图：尺寸必须与 MUI 的约定一致，写错 NSIS 会静默拉伸/裁切。 */
const ART = [
  { svg: "src-tauri/icons/nsis-art/sidebar.svg", bmp: "src-tauri/icons/nsis-sidebar.bmp", w: 164, h: 314 },
  { svg: "src-tauri/icons/nsis-art/header.svg", bmp: "src-tauri/icons/nsis-header.bmp", w: 150, h: 57 },
];

const root = process.cwd();

function findBrowser() {
  for (const candidate of EDGE_CANDIDATES) {
    if (existsSync(candidate)) return candidate;
  }
  throw new Error(
    "找不到 Edge/Chrome。用 TIMERBOX_BROWSER 指定可执行文件路径，例如\n" +
      '  TIMERBOX_BROWSER="/c/Program Files/.../msedge.exe" node scripts/gen-installer-art.mjs',
  );
}

/** 截一张精确 w×h 的 PNG：SVG 内联成 data URI，避免 file:// 与转义两个坑。 */
function render(browser, svgPath, w, h, outPng) {
  const svg = readFileSync(svgPath).toString("base64");
  const html = `<!doctype html><meta charset="utf-8"><style>
html,body{margin:0;padding:0;overflow:hidden;background:#fff}
img{display:block;width:${w}px;height:${h}px}
</style><img src="data:image/svg+xml;base64,${svg}" width="${w}" height="${h}">`;
  const work = mkdtempSync(join(tmpdir(), "timerbox-art-"));
  const page = join(work, "art.html");
  writeFileSync(page, html);
  try {
    execFileSync(
      browser,
      [
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--no-first-run",
        "--force-device-scale-factor=1",
        `--user-data-dir=${join(work, "profile")}`,
        `--screenshot=${outPng}`,
        `--window-size=${w},${h}`,
        "file:///" + page.replace(/\\/g, "/"),
      ],
      { stdio: ["ignore", "ignore", "pipe"] },
    );
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

/** 解 PNG：只支持 8bit、非隔行、colorType 0/2/4/6——够用，且出错时说得清。 */
function decodePng(buf) {
  if (buf.readUInt32BE(0) !== 0x89504e47) throw new Error("不是 PNG");
  let off = 8;
  let w = 0;
  let h = 0;
  let depth = 0;
  let colorType = 0;
  const idat = [];
  while (off < buf.length) {
    const len = buf.readUInt32BE(off);
    const type = buf.toString("ascii", off + 4, off + 8);
    if (type === "IHDR") {
      w = buf.readUInt32BE(off + 8);
      h = buf.readUInt32BE(off + 12);
      depth = buf[off + 16];
      colorType = buf[off + 17];
      if (buf[off + 20] !== 0) throw new Error("不支持隔行 PNG");
    } else if (type === "IDAT") {
      idat.push(buf.subarray(off + 8, off + 8 + len));
    }
    off += 12 + len;
  }
  if (depth !== 8) throw new Error(`只支持 8bit PNG，实际 ${depth}bit`);
  const bpp = { 0: 1, 2: 3, 4: 2, 6: 4 }[colorType];
  if (!bpp) throw new Error(`不支持 colorType ${colorType}`);

  const raw = inflateSync(Buffer.concat(idat));
  const stride = w * bpp;
  const rows = [];
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < h; y++) {
    const filter = raw[y * (stride + 1)];
    const line = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let i = 0; i < stride; i++) {
      const a = i >= bpp ? line[i - bpp] : 0;
      const b = prev[i];
      const c = i >= bpp ? prev[i - bpp] : 0;
      if (filter === 1) line[i] = (line[i] + a) & 255;
      else if (filter === 2) line[i] = (line[i] + b) & 255;
      else if (filter === 3) line[i] = (line[i] + ((a + b) >> 1)) & 255;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        line[i] = (line[i] + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c)) & 255;
      }
    }
    rows.push(line);
    prev = line;
  }
  return { w, h, bpp, colorType, rows };
}

/** 写 24bpp BMP：行序自下而上、BGR、每行补到 4 字节边界。 */
function encodeBmp({ w, h, bpp, colorType, rows }) {
  const stride = (w * 3 + 3) & ~3;
  const pixels = Buffer.alloc(stride * h);
  for (let y = 0; y < h; y++) {
    const src = rows[y];
    const dst = (h - 1 - y) * stride; // BMP 是 bottom-up
    for (let x = 0; x < w; x++) {
      const o = x * bpp;
      let r;
      let g;
      let b;
      if (colorType === 0) {
        r = g = b = src[o];
      } else {
        r = src[o];
        g = src[o + 1];
        b = src[o + 2];
        // 有 alpha 就先合成到白底：NSIS 不认透明，留着会让图变花
        if (bpp === 4 || bpp === 2) {
          const a = (bpp === 4 ? src[o + 3] : src[o + 3]) / 255;
          r = Math.round(r * a + 255 * (1 - a));
          g = Math.round(g * a + 255 * (1 - a));
          b = Math.round(b * a + 255 * (1 - a));
        }
      }
      pixels[dst + x * 3] = b;
      pixels[dst + x * 3 + 1] = g;
      pixels[dst + x * 3 + 2] = r;
    }
  }

  const header = Buffer.alloc(54);
  header.write("BM", 0, "ascii");
  header.writeUInt32LE(54 + pixels.length, 2);
  header.writeUInt32LE(54, 10); // 像素数据偏移
  header.writeUInt32LE(40, 14); // BITMAPINFOHEADER
  header.writeInt32LE(w, 18);
  header.writeInt32LE(h, 22); // 正数 = bottom-up
  header.writeUInt16LE(1, 26); // planes
  header.writeUInt16LE(24, 28); // bpp
  header.writeUInt32LE(0, 30); // 不压缩
  header.writeUInt32LE(pixels.length, 34);
  header.writeInt32LE(2835, 38); // 72 DPI
  header.writeInt32LE(2835, 42);
  return Buffer.concat([header, pixels]);
}

function check() {
  let bad = 0;
  for (const item of ART) {
    if (!existsSync(item.bmp)) {
      console.error(`❌ 缺少 ${item.bmp}`);
      bad++;
      continue;
    }
    const buf = readFileSync(item.bmp);
    if (buf.toString("ascii", 0, 2) !== "BM") {
      console.error(`❌ ${item.bmp} 不是 BMP`);
      bad++;
      continue;
    }
    const w = buf.readInt32LE(18);
    const h = Math.abs(buf.readInt32LE(22));
    const bpp = buf.readUInt16LE(28);
    if (w !== item.w || h !== item.h || bpp !== 24) {
      console.error(`❌ ${item.bmp} 是 ${w}x${h} ${bpp}bpp，应为 ${item.w}x${item.h} 24bpp`);
      bad++;
      continue;
    }
    console.log(`✅ ${item.bmp} ${w}x${h} 24bpp`);
  }
  if (bad) process.exit(1);
}

if (process.argv.includes("--check")) {
  check();
} else {
  const browser = findBrowser();
  for (const item of ART) {
    const png = join(tmpdir(), `timerbox-${item.w}x${item.h}.png`);
    render(browser, join(root, item.svg), item.w, item.h, png);
    const decoded = decodePng(readFileSync(png));
    if (decoded.w !== item.w || decoded.h !== item.h) {
      throw new Error(`截图尺寸不对：要 ${item.w}x${item.h}，得到 ${decoded.w}x${decoded.h}`);
    }
    const bmp = encodeBmp(decoded);
    writeFileSync(join(root, item.bmp), bmp);
    rmSync(png, { force: true });
    console.log(`✅ ${item.bmp} ${item.w}x${item.h} ${bmp.length}B`);
  }
}
