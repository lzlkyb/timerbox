import { describe, expect, it } from "vitest";
import { etaLabel, formatCheckedAt, humanSize, humanSpeed } from "./progress";

describe("剩余时间", () => {
  it("总量与速率都有效时给出秒数", () => {
    // 10MB 已下 2MB，剩 8MB，1MB/s ⇒ 8 秒
    expect(etaLabel(10 * 1024 * 1024, 2 * 1024 * 1024, 1024 * 1024)).toBe("剩余 8 秒");
  });

  it("不足 3 秒说「即将完成」，而不是「剩余 1 秒」", () => {
    expect(etaLabel(1000 * 1024, 998 * 1024, 1024 * 1024)).toBe("即将完成");
  });

  it("超过一分钟换算成分秒", () => {
    // 150 秒
    expect(etaLabel(150 * 1024 * 1024, 0, 1024 * 1024)).toBe("剩余 2 分 30 秒");
  });

  it("总量未知时不算：分母没有，算出来也是假的", () => {
    expect(etaLabel(0, 5 * 1024 * 1024, 1024 * 1024)).toBeNull();
  });

  it("速率低于 1KB/s 时不算：这与旁边速度位的门槛必须一致", () => {
    expect(humanSpeed(500)).toBe("");
    expect(etaLabel(10 * 1024 * 1024, 0, 500)).toBeNull();
  });

  it("已下字节超过总量时不出现负数", () => {
    const label = etaLabel(1024 * 1024, 2 * 1024 * 1024, 1024 * 1024);
    expect(label).toBe("即将完成");
  });

  it("NaN / Infinity 不让界面崩", () => {
    // 非有限值一律不参与计算：宁可空着，也别显示「剩余 NaN 秒」
    expect(etaLabel(1024, 0, Number.NaN)).toBeNull();
    expect(etaLabel(1024, 0, Number.POSITIVE_INFINITY)).toBeNull();
  });
});

describe("人读格式", () => {
  it("按量级选单位", () => {
    expect(humanSize(512)).toBe("512 B");
    expect(humanSize(2048)).toBe("2 KB");
    expect(humanSize(5 * 1024 * 1024)).toBe("5.0 MB");
  });

  it("速度按量级选单位", () => {
    expect(humanSpeed(2048)).toBe("2 KB/s");
    expect(humanSpeed(2 * 1024 * 1024)).toBe("2.00 MB/s");
  });
});

describe("上次检查时间", () => {
  it("没查过时明说，不显示 1970", () => {
    expect(formatCheckedAt(null)).toBe("尚未检查");
    expect(formatCheckedAt(0)).toBe("尚未检查");
  });

  it("有值按月日时分展示", () => {
    const t = new Date(2026, 11, 13, 8, 5).getTime();
    expect(formatCheckedAt(t)).toBe("上次检查 12-13 08:05");
  });
});
