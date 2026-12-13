import assert from "node:assert/strict";
import test from "node:test";
import { isUpToDate, parseChangelog, render } from "./gen-changelog.mjs";

test("生成物只差换行符时算最新：Windows 检出成 CRLF 不该误报", () => {
  const output = render([
    { version: "0.3.0", date: "2026-12-20", summary: "摘要", items: [] },
  ]);

  assert.equal(isUpToDate(output, output), true, "原样应通过");
  assert.equal(
    isUpToDate(output.replace(/\n/g, "\r\n"), output),
    true,
    "CRLF 检出应通过",
  );
  assert.equal(isUpToDate("", output), false, "空文件是不一致");
  assert.equal(isUpToDate(`${output}\n`, output), false, "多一个空行是不一致");
  assert.equal(
    isUpToDate(output.replace("0.3.0", "0.3.1"), output),
    false,
    "内容变了必须算不一致",
  );
});

const md = (...lines) => lines.join("\n");

test("按「## [版本] - 日期」切段，摘要与条目分开收", () => {
  const entries = parseChangelog(
    md(
      "# 更新日志",
      "",
      "## [0.3.0] - 2026-12-20",
      "",
      "### 更新摘要",
      "云端能代跑的任务更多了。",
      "",
      "### 新增",
      "- **任务能交给云端了**：以前电脑得开着，现在关机也会按时间表跑。",
      "",
      "### 修复",
      "- **换账号后不会再用旧登录**：以前会拿上一份凭据，现在只用当前启用的。",
    ),
  );

  assert.equal(entries.length, 1);
  const [entry] = entries;
  assert.equal(entry.version, "0.3.0");
  assert.equal(entry.date, "2026-12-20");
  assert.equal(entry.summary, "云端能代跑的任务更多了。");
  assert.equal(entry.items.length, 2);
  assert.deepEqual(entry.items[0], {
    category: "新增",
    title: "任务能交给云端了",
    text: "以前电脑得开着，现在关机也会按时间表跑。",
  });
  assert.equal(entry.items[1].category, "修复");
});

test("Unreleased 段不进更新历史", () => {
  const entries = parseChangelog(
    md(
      "## [Unreleased]",
      "",
      "### 新增",
      "- **还没发的东西**：写在这里只是草稿。",
      "",
      "## [0.2.2] - 2026-12-11",
      "",
      "### 修复",
      "- **已经发了的**：这条才该出现。",
    ),
  );

  assert.deepEqual(
    entries.map((e) => e.version),
    ["0.2.2"],
  );
});

test("版本顺序与文件物理顺序无关，一律按版本降序", () => {
  const entries = parseChangelog(
    md(
      "## [0.2.0] - 2026-12-01",
      "### 修复",
      "- **旧的**：先写。",
      "## [0.10.0] - 2026-12-20",
      "### 修复",
      "- **新的**：后写。",
    ),
  );

  assert.deepEqual(
    entries.map((e) => e.version),
    ["0.10.0", "0.2.0"],
  );
});

test("折行的条目粘回上一条，不会长出一条没有分类的", () => {
  const entries = parseChangelog(
    md(
      "## [0.3.0] - 2026-12-20",
      "### 修复",
      "- **一句话很长**：前半句在这里，",
      "后半句折到了下一行。",
    ),
  );

  assert.equal(entries[0].items.length, 1);
  assert.equal(entries[0].items[0].text, "前半句在这里， 后半句折到了下一行。");
});

test("没按「**标题**：」写的条目照样收，标题留空", () => {
  const entries = parseChangelog(
    md("## [0.3.0] - 2026-12-20", "### 优化", "- 以前是一整行，没有一个短标题。"),
  );

  assert.deepEqual(entries[0].items[0], {
    category: "优化",
    title: "",
    text: "以前是一整行，没有一个短标题。",
  });
});

test("摘要既接受列表也接受裸句", () => {
  const entries = parseChangelog(
    md(
      "## [0.3.0] - 2026-12-20",
      "### 更新摘要",
      "- 第一句。",
      "第二句。",
      "### 修复",
      "- **某条**：说明。",
    ),
  );

  assert.equal(entries[0].summary, "第一句。 第二句。");
});

test("只留最近 N 个版本", () => {
  const entries = parseChangelog(
    md(
      "## [0.3.0] - 2026-12-20",
      "## [0.2.0] - 2026-12-01",
      "## [0.1.0] - 2026-11-01",
    ),
    2,
  );

  assert.deepEqual(
    entries.map((e) => e.version),
    ["0.3.0", "0.2.0"],
  );
});

test("没有可识别的版本段时返回空数组，交给调用方报错", () => {
  assert.deepEqual(parseChangelog("# 只有标题\n\n随便写点什么"), []);
});

test("生成的模块是合法 TS：引号转义正确，且空条目不会渲染出空行数组", () => {
  const output = render([
    {
      version: "0.3.0",
      date: "2026-12-20",
      summary: '带"引号"的摘要',
      items: [],
    },
  ]);

  assert.match(output, /DO NOT EDIT/);
  assert.match(output, /summary: "带\\"引号\\"的摘要"/);
  assert.match(output, /items: \[\],/);
});
