import { describe, expect, it } from "vitest";
import { parseReleaseNotes } from "./UpdateNotes";

describe("parseReleaseNotes", () => {
  it("解析更新摘要与分类条目", () => {
    const blocks = parseReleaseNotes(
      [
        "### 更新摘要",
        "修了更新下载失败时只显示「下载失败」的问题。",
        "",
        "### 修复",
        "- 验签失败现在单独提示",
        "- 取消下载后不再弹错误",
        "",
        "### 新增",
        "- 定时检查更新",
      ].join("\n")
    );

    expect(blocks[0]).toEqual({
      type: "summary",
      text: "修了更新下载失败时只显示「下载失败」的问题。",
    });
    expect(blocks[1]).toEqual({
      type: "cat",
      label: "修复",
      items: ["验签失败现在单独提示", "取消下载后不再弹错误"],
    });
    expect(blocks[2]).toEqual({
      type: "cat",
      label: "新增",
      items: ["定时检查更新"],
    });
  });

  it("没有小节结构时退化成摘要，不会渲染空白", () => {
    const blocks = parseReleaseNotes("TimerBox 0.2.0 已发布");
    expect(blocks).toEqual([{ type: "summary", text: "TimerBox 0.2.0 已发布" }]);
  });

  it("忽略空正文", () => {
    expect(parseReleaseNotes("   \n")).toEqual([]);
  });
});
