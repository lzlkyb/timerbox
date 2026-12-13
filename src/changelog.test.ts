import { beforeEach, describe, expect, it } from "vitest";
import {
  categoryCounts,
  compareVersion,
  highlights,
  markSeen,
  unreadCount,
  unreadEntries,
  versionsBetween,
} from "./changelog";
import type { ChangelogEntry, ChangelogItem } from "./changelog.generated";

const item = (category: string): ChangelogItem => ({ category, title: category, text: "说明" });

const entry = (version: string, items = 1): ChangelogEntry => ({
  version,
  date: "2026-12-20",
  summary: `${version} 的摘要`,
  items: Array.from({ length: items }, (_, i) => ({
    category: "修复",
    title: `第 ${i + 1} 条`,
    text: "说明",
  })),
});

/** 新 → 旧，和生成物顺序一致 */
const ENTRIES = [entry("0.4.0", 2), entry("0.3.0", 3), entry("0.2.2")];

describe("版本比较", () => {
  it("按数字段比较，不会把 0.10 当成比 0.9 小", () => {
    expect(compareVersion("0.10.0", "0.9.0")).toBeGreaterThan(0);
    expect(compareVersion("0.2.2", "0.2.2")).toBe(0);
    expect(compareVersion("0.2.1", "0.2.2")).toBeLessThan(0);
  });
});

describe("未读更新", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("从没看过不算未读：首次安装不该一进来就挂红点", () => {
    expect(unreadEntries("", ENTRIES)).toEqual([]);
    expect(unreadCount("", ENTRIES)).toBe(0);
  });

  it("按条目数算未读，不是按版本数", () => {
    // 0.4.0 两条 + 0.3.0 三条
    expect(unreadCount("0.2.2", ENTRIES)).toBe(5);
  });

  it("已看过最新版时没有未读", () => {
    expect(unreadCount("0.4.0", ENTRIES)).toBe(0);
  });

  it("标记已读后再问就没有未读了", () => {
    markSeen("0.4.0");
    expect(unreadCount(undefined, ENTRIES)).toBe(0);
  });

  it("标记的是最新版时，下个版本发布后又会变成未读", () => {
    markSeen("0.3.0");
    expect(unreadCount(undefined, ENTRIES)).toBe(2);
  });
});

describe("跨版本聚合", () => {
  it("含目标版、不含起点版", () => {
    expect(versionsBetween("0.2.2", "0.4.0", ENTRIES).map((e) => e.version)).toEqual([
      "0.4.0",
      "0.3.0",
    ]);
  });

  it("只升一个版本时只返回那一个", () => {
    expect(versionsBetween("0.3.0", "0.4.0", ENTRIES).map((e) => e.version)).toEqual(["0.4.0"]);
  });

  it("版本相同或倒退时返回空，不瞎列", () => {
    expect(versionsBetween("0.4.0", "0.4.0", ENTRIES)).toEqual([]);
    expect(versionsBetween("0.4.0", "0.3.0", ENTRIES)).toEqual([]);
  });

  it("缺版本号时不抛错", () => {
    expect(versionsBetween("", "0.4.0", ENTRIES)).toEqual([]);
  });
});

describe("分类计数", () => {
  it("跨版本累加，顺序按首次出现而不是按数量排", () => {
    const entries: ChangelogEntry[] = [
      { version: "0.4.0", date: "", summary: "", items: [item("修复"), item("新增")] },
      { version: "0.3.0", date: "", summary: "", items: [item("修复"), item("新增"), item("修复")] },
    ];
    // 修复出现得早且更多，但顺序由「谁先出现」决定，好和下面对应的条目对得上
    expect(categoryCounts(entries)).toEqual([
      { label: "修复", count: 3 },
      { label: "新增", count: 2 },
    ]);
  });

  it("没有条目时是空表", () => {
    expect(categoryCounts([])).toEqual([]);
  });
});

describe("升级亮点", () => {
  const multi: ChangelogEntry[] = [
    { version: "0.4.0", date: "", summary: "", items: [item("优化"), item("新增"), item("安全")] },
    { version: "0.3.0", date: "", summary: "", items: [item("修复"), item("优化")] },
    { version: "0.2.2", date: "", summary: "", items: [item("变更")] },
  ];

  it("每个版本最多取一条，不会三条全来自最新那版", () => {
    const picked = highlights(multi, 3);
    expect(picked.map((p) => p.version)).toEqual(["0.4.0", "0.3.0", "0.2.2"]);
  });

  it("同一版里挑重要度最高的那条", () => {
    // 0.4.0 有 优化/新增/安全，安全排在新增前面
    expect(highlights(multi, 3)[0].item.category).toBe("安全");
    // 0.3.0 有 修复/优化
    expect(highlights(multi, 3)[1].item.category).toBe("修复");
  });

  it("认不出的分类排最后，但不会被丢掉", () => {
    const odd: ChangelogEntry[] = [
      { version: "0.4.0", date: "", summary: "", items: [item("其它"), item("修复")] },
    ];
    expect(highlights(odd, 1)[0].item.category).toBe("修复");
  });

  it("limit 生效，版本不够时就有几条给几条", () => {
    expect(highlights(multi, 1)).toHaveLength(1);
    expect(highlights([multi[2]], 3)).toHaveLength(1);
  });

  it("不改动传进来的版本表（挑了不等于重排原数据）", () => {
    const before = multi[0].items.map((i) => i.category);
    highlights(multi, 3);
    expect(multi[0].items.map((i) => i.category)).toEqual(before);
  });
});
