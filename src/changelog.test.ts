import { beforeEach, describe, expect, it } from "vitest";
import { compareVersion, markSeen, unreadCount, unreadEntries, versionsBetween } from "./changelog";
import type { ChangelogEntry } from "./changelog.generated";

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
