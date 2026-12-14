import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { bmpInfo, checkBrand, icoSizes, pngSize } from "./check-brand.mjs";

/** 真实仓库的只读视图：既用来验「现在的仓库是干净的」，也是篡改用例的底座。 */
function realIo(overrides = {}) {
  return {
    exists: (p) => (p in overrides ? overrides[p] !== null : existsReal(p)),
    buffer: (p) => (p in overrides ? Buffer.from(overrides[p]) : readFileSync(p)),
    text: (p) => (p in overrides ? String(overrides[p]) : readFileSync(p, "utf8")),
  };
}

const existsReal = (p) => {
  try {
    readFileSync(p);
    return true;
  } catch {
    return false;
  }
};

const realConf = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
const clone = (conf) => structuredClone(conf);

test("真实仓库通过：这一条防的是「测试全绿但仓库坏着」", () => {
  assert.deepEqual(checkBrand(realConf, realIo()), []);
});

test("少了 sidebarImage 会报，并点名是哪一项", () => {
  const conf = clone(realConf);
  delete conf.bundle.windows.nsis.sidebarImage;
  const issues = checkBrand(conf, realIo());
  assert.equal(issues.length, 1);
  assert.match(issues[0], /sidebarImage/);
});

test("安装器语言丢了简体中文会报", () => {
  const conf = clone(realConf);
  conf.bundle.windows.nsis.languages = ["English"];
  const issues = checkBrand(conf, realIo());
  assert.ok(issues.some((i) => /SimpChinese/.test(i)), issues.join("\n"));
});

test("卸载器图标没跟着安装器走会报", () => {
  const conf = clone(realConf);
  conf.bundle.windows.nsis.uninstallerIcon = "icons/tray-template.png";
  const issues = checkBrand(conf, realIo());
  assert.ok(issues.some((i) => /uninstallerIcon/.test(i)), issues.join("\n"));
});

test("发布者/版权/主页任一为空会报", () => {
  for (const key of ["publisher", "copyright", "homepage"]) {
    const conf = clone(realConf);
    conf.bundle[key] = "";
    const issues = checkBrand(conf, realIo());
    assert.ok(issues.some((i) => i.includes(`bundle.${key}`)), `${key}: ${issues.join("\n")}`);
  }
});

test("模板自带的第三方 logo 又出现会报", () => {
  const io = realIo({ "public/tauri.svg": "<svg/>" });
  const issues = checkBrand(realConf, io);
  assert.ok(issues.some((i) => i.includes("public/tauri.svg")), issues.join("\n"));
});

test("网页端与桌面端的标不一致会报", () => {
  const io = realIo({ "cloud/assets/timerbox.svg": "<svg>别的标</svg>" });
  const issues = checkBrand(realConf, io);
  assert.ok(issues.some((i) => /内容不一致/.test(i)), issues.join("\n"));
});

test("换标后没同步安装器美术稿会报", () => {
  const art = "src-tauri/icons/nsis-art/sidebar.svg";
  const io = realIo({
    [art]: readFileSync(art, "utf8").replace(/d="M23 19[^"]*"/, 'd="M30 30h1"'),
  });
  const issues = checkBrand(realConf, io);
  assert.ok(issues.some((i) => i.includes(art)), issues.join("\n"));
});

test("ico 档位解析：真实的 icon.ico 含 16/32/48/256", () => {
  const sizes = icoSizes(readFileSync("src-tauri/icons/icon.ico"));
  for (const size of [16, 32, 48, 256]) assert.ok(sizes.includes(size), `${size}: ${sizes}`);
});

test("BMP 解析：侧栏图是 164x314 24bpp", () => {
  assert.deepEqual(bmpInfo(readFileSync("src-tauri/icons/nsis-sidebar.bmp")), {
    w: 164,
    h: 314,
    bpp: 24,
  });
});

test("PNG 尺寸解析读的是 IHDR 而不是文件大小", () => {
  assert.deepEqual(pngSize(readFileSync("src-tauri/icons/128x128@2x.png")), { w: 256, h: 256 });
});

// check-brand 用 readFileSync(…, "utf8") 直接比两个标的内容，所以结果依赖
// **检出时的换行**。只给 cloud/ 钉 eol=lf 时，public/timerbox.svg 在
// Windows runner 上（core.autocrlf=true）会被检出成 CRLF，CI 红而本地绿。
// 这条守卫直接读 .gitattributes，防止以后加了新标又漏配规则。
test("所有 svg 都被钉成 eol=lf：否则 CI 与本地比对结果不一致", () => {
  const attrs = readFileSync(".gitattributes", "utf8");
  const rules = attrs
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"));
  assert.ok(
    rules.some((rule) => /^\*\.svg\s.*eol=lf/.test(rule)),
    ".gitattributes 缺少 *.svg text eol=lf",
  );
});
