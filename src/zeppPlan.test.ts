import { describe, expect, it } from "vitest";
import {
  decidePlan,
  formatCompactRange,
  formatRange,
  planToday,
  segmentBounds,
  stepBounds,
  swingFactor,
  type StepSettings,
} from "./zeppPlan";
import { normalizeStepSettings, sanitizeSegments } from "./normalize";

function s(over: Partial<StepSettings> = {}): StepSettings {
  return {
    min_step: 18000,
    max_step: 25000,
    verify: true,
    auto_bind: true,
    step_mode: "range",
    fixed_step: 20000,
    segments: [],
    ramp_floor_pct: 60,
    ramp_end: "22:00",
    daily_cap: 0,
    inc_min: 150,
    inc_max: 800,
    keep_higher: true,
    readback_retries: 3,
    readback_interval_secs: 1,
    repost_on_mismatch: false,
    device_id: "",
    min_gap_mins: 0,
    daily_swing_pct: 0,
    daily_goal: 0,
    stagger_mins: 0,
    ...over,
  };
}

describe("与后端共享的公式向量（文档 §8.3）", () => {
  it("range 默认 60% + 22:00", () => {
    expect(stepBounds(s(), 5 * 60)).toEqual({ lo: 10800, hi: 15000 });
    expect(stepBounds(s(), 22 * 60)).toEqual({ lo: 18000, hi: 25000 });
  });

  it("range 截止 10:00、08:30 → rate 0.85", () => {
    const x = s({ ramp_end: "10:00" });
    expect(stepBounds(x, 8 * 60 + 30)).toEqual({ lo: 15300, hi: 21250 });
  });

  it("floor=1.0 任意时刻都是完整区间", () => {
    const x = s({ ramp_floor_pct: 100 });
    expect(stepBounds(x, 0)).toEqual({ lo: 18000, hi: 25000 });
  });

  it("fixed 任意时刻单值", () => {
    const x = s({ step_mode: "fixed", fixed_step: 20000 });
    const d = decidePlan({ settings: x, minutes: 300, current: null, planned_remaining: 1, swing: 1 });
    expect(d).toMatchObject({ kind: "target", lo: 20000, hi: 20000, exact: true });
  });

  it("segments 按时刻落入对应段", () => {
    const x = s({
      step_mode: "segments",
      segments: [
        { from: "00:00", to: "09:00", min_step: 2000, max_step: 4000 },
        { from: "09:00", to: "18:00", min_step: 8000, max_step: 12000 },
        { from: "18:00", to: "24:00", min_step: 15000, max_step: 20000 },
      ],
    });
    expect(segmentBounds(x, 8 * 60 + 30)).toEqual({ lo: 2000, hi: 4000 });
    expect(segmentBounds(x, 23 * 60 + 50)).toEqual({ lo: 15000, hi: 20000 });
    expect(segmentBounds(x, 12 * 60)).toEqual({ lo: 8000, hi: 12000 });
  });

  it("daily_cap 截断与跳过", () => {
    const x = s({ daily_cap: 25000 });
    const d = decidePlan({ settings: x, minutes: 22 * 60, current: 0, planned_remaining: 1, swing: 1 });
    expect(d).toMatchObject({ kind: "target", lo: 18000, hi: 25000 });
    const reached = decidePlan({ settings: x, minutes: 22 * 60, current: 25000, planned_remaining: 1, swing: 1 });
    expect(reached.kind).toBe("skip");
    const low = s({ daily_cap: 15000 });
    // 05:00 折算区间 10800–15000，上界正好被 cap 压到 15000，下界不变
    const cut = decidePlan({ settings: low, minutes: 5 * 60, current: null, planned_remaining: 1, swing: 1 });
    expect(cut).toMatchObject({ kind: "target", lo: 10800, hi: 15000 });
  });

  it("incremental 区间与 daily_goal 等分", () => {
    const inc = s({
      step_mode: "incremental",
      min_step: 100,
      max_step: 200,
      daily_cap: 0,
    });
    const d = decidePlan({ settings: inc, minutes: 600, current: 5200, planned_remaining: 1, swing: 1 });
    expect(d).toMatchObject({ kind: "target", lo: 5350, hi: 6000 });

    const goal = s({ step_mode: "incremental", daily_goal: 20000 });
    const cases: [number, number, number][] = [
      [0, 3, 6667],
      [6667, 2, 13334],
      [13334, 1, 20000],
    ];
    for (const [cur, remaining, want] of cases) {
      const got = decidePlan({ settings: goal, minutes: 720, current: cur, planned_remaining: remaining, swing: 1 });
      expect(got).toMatchObject({ kind: "target", lo: want, hi: want, exact: true });
    }
    const done = decidePlan({ settings: goal, minutes: 720, current: 20000, planned_remaining: 1, swing: 1 });
    expect(done).toEqual({ kind: "skip", reason: "今日目标已达成" });
    // 目标被 daily_cap 截断
    const capped = decidePlan({
      settings: s({ step_mode: "incremental", daily_goal: 20000, daily_cap: 15000 }),
      minutes: 720,
      current: 0,
      planned_remaining: 1,
      swing: 1,
    });
    expect(capped).toMatchObject({ kind: "target", lo: 15000, hi: 15000 });
  });

  it("daily_swing_pct 跨端同一系数", () => {
    // 与 cloud/src/zepp_策略.rs 的单测同输入同结果（md5("task-1:2026-12-18")）
    const f = swingFactor(10, "task-1", "2026-12-18");
    expect(f).toBeCloseTo(0.9824991079512984, 12);
    expect(swingFactor(10, "task-1", "2026-12-18")).toBe(f);
    expect(swingFactor(0, "task-1", "2026-12-18")).toBe(1);
    expect(f).toBeGreaterThanOrEqual(0.9);
    expect(f).toBeLessThanOrEqual(1.1);
  });
});

describe("normalizeStepSettings 与后端 sanitize 同口径", () => {
  it("旧配置补全默认值", () => {
    const n = normalizeStepSettings({ min_step: 18000, max_step: 25000, verify: true, auto_bind: true });
    expect(n).toEqual(s());
  });

  it("反向交换、超界钳制、非法回落", () => {
    const n = normalizeStepSettings({
      min_step: 30000,
      max_step: 20000,
      ramp_floor_pct: 5,
      ramp_end: "99:99",
      inc_min: 9000,
      inc_max: 100,
      readback_retries: 0,
      readback_interval_secs: 99,
      daily_swing_pct: 90,
      min_gap_mins: 9999,
      device_id: "ab:cd ef",
      step_mode: "weird" as StepSettings["step_mode"],
    });
    expect([n.min_step, n.max_step]).toEqual([20000, 30000]);
    expect(n.ramp_floor_pct).toBe(30);
    expect(n.ramp_end).toBe("22:00");
    expect([n.inc_min, n.inc_max]).toEqual([100, 5000]);
    expect(n.readback_retries).toBe(1);
    expect(n.readback_interval_secs).toBe(10);
    expect(n.daily_swing_pct).toBe(15);
    expect(n.min_gap_mins).toBe(720);
    expect(n.device_id).toBe("ABCDEF");
    expect(n.step_mode).toBe("range");
  });

  it("分段校验：必须覆盖全天，否则整组丢弃并退回 range", () => {
    expect(sanitizeSegments([
      { from: "09:00", to: "18:00", min_step: 9000, max_step: 8000 },
    ])).toEqual([]);
    const ok = sanitizeSegments([
      { from: "18:00", to: "24:00", min_step: 15000, max_step: 20000 },
      { from: "00:00", to: "09:00", min_step: 2000, max_step: 4000 },
      { from: "09:00", to: "18:00", min_step: 8000, max_step: 12000 },
    ]);
    expect(ok.map((x) => x.from)).toEqual(["00:00", "09:00", "18:00"]);
    expect(ok[0].max_step).toBe(4000);
    const n = normalizeStepSettings({ step_mode: "segments", segments: [{ from: "09:00", to: "18:00", min_step: 1, max_step: 2 }] });
    expect(n.step_mode).toBe("range");
  });

  it("incremental 强制开启回读", () => {
    const n = normalizeStepSettings({ step_mode: "incremental", verify: false });
    expect(n.verify).toBe(true);
  });
});

describe("今日时间线与预测", () => {
  const day = (h: number, m: number) => new Date(2026, 11, 18, h, m, 0, 0); // 2026-12-18 周五

  it("range 上界含随机延迟，今日终值取最后一次", () => {
    const plan = planToday({
      settings: s(),
      schedule: { times: ["12:39", "22:49"], weekdays: [5], jitter_mins: 10 },
      now: day(12, 0),
      taskId: "zepp-step",
      current: null,
    });
    expect(plan.slots.map((p) => p.time)).toEqual(["12:39", "22:49"]);
    // 12:39（及 +10 分钟延迟）都还在 60% 下限，区间就是 10800–15000；22:49 满额
    expect(plan.slots[0]).toMatchObject({ lo: 10800, hi: 15000 });
    expect(plan.slots[1]).toMatchObject({ lo: 18000, hi: 25000 });
    expect(plan.finalHi).toBe(25000);
    expect(plan.notes.join("")).toContain("按时刻折算");
  });

  it("range 上界确实按「计划点 + 随机延迟上限」折算", () => {
    const plan = planToday({
      settings: s(),
      schedule: { times: ["21:50"], weekdays: [5], jitter_mins: 30 },
      now: day(21, 0),
    });
    expect(plan.slots[0]).toMatchObject({ lo: 17863, hi: 25000 });
  });

  it("fixed 为单值；延迟不改变它", () => {
    const plan = planToday({
      settings: s({ step_mode: "fixed", fixed_step: 20000 }),
      schedule: { times: ["08:30"], weekdays: [5], jitter_mins: 30 },
      now: day(7, 0),
    });
    expect(plan.slots[0]).toMatchObject({ lo: 20000, hi: 20000, exact: true });
    expect(plan.finalExact).toBe(true);
  });

  it("segments 跨段合并并标注", () => {
    const x = s({
      step_mode: "segments",
      segments: [
        { from: "00:00", to: "09:00", min_step: 2000, max_step: 4000 },
        { from: "09:00", to: "24:00", min_step: 15000, max_step: 20000 },
      ],
    });
    const plan = planToday({
      settings: x,
      schedule: { times: ["08:55"], weekdays: [5], jitter_mins: 10 },
      now: day(8, 0),
    });
    expect(plan.slots[0]).toMatchObject({ lo: 2000, hi: 20000 });
    expect(plan.slots[0].note).toContain("两段合并");
  });

  it("incremental + daily_goal 给出确切数字与进度", () => {
    const plan = planToday({
      settings: s({ step_mode: "incremental", daily_goal: 20000, verify: true }),
      schedule: { times: ["12:39", "18:00", "22:49"], weekdays: [5], jitter_mins: 10 },
      now: day(12, 0),
      current: 0,
    });
    expect(plan.slots.map((p) => p.hi)).toEqual([6667, 13334, 20000]);
    expect(plan.slots.every((p) => p.exact)).toBe(true);
    expect(plan.slots.map((p) => [p.from, p.to])).toEqual([[0, 6667], [6667, 13334], [13334, 20000]]);
    expect(plan.finalExact).toBe(true);
    expect(plan.finalHi).toBe(20000);
  });

  it("incremental 不带目标时给出每次只多走的区间与逐点预估", () => {
    const plan = planToday({
      settings: s({ step_mode: "incremental", inc_min: 150, inc_max: 800 }),
      schedule: { times: ["12:39", "22:49"], weekdays: [5], jitter_mins: 0 },
      now: day(12, 0),
      current: 5000,
    });
    expect(plan.slots[0]).toMatchObject({ lo: 5150, hi: 5800, addLo: 150, addHi: 800, from: 5000, to: 5800 });
    expect(plan.slots[1]).toMatchObject({ addLo: 150, addHi: 800 });
    // 每次按上界 800 估算：5000 → 5800 → 6600
    expect(plan.finalHi).toBe(6600);
    expect(plan.finalExact).toBe(false);
  });

  it("min_gap 间隔不足的计划点标注跳过", () => {
    const plan = planToday({
      settings: s({ min_gap_mins: 30 }),
      schedule: { times: ["08:30", "08:45", "22:49"], weekdays: [5], jitter_mins: 0 },
      now: day(8, 0),
    });
    expect(plan.slots[0].skip).toBeUndefined();
    expect(plan.slots[1].skip).toContain("将跳过");
    expect(plan.plannedCount).toBe(2);
  });

  it("今天已无剩余点时显示明天第一个点", () => {
    const plan = planToday({
      settings: s(),
      schedule: { times: ["08:30", "22:49"], weekdays: [5], jitter_mins: 0 },
      now: day(23, 30),
    });
    expect(plan.nextIsTomorrow).toBe(true);
    // 12-18 是周五，明天周六不在 weekdays → 顺延到下一个周五 12-25? 不：weekdays 只有 [5]，所以是下周五
    expect(plan.slots[0].tomorrow).toBe(true);
    expect(plan.slots[0].time).toBe("08:30");
  });

  it("紧凑与完整格式化", () => {
    expect(formatRange(10800, 15900)).toBe("10,800–15,900 步");
    expect(formatRange(20000, 20000)).toBe("20,000 步");
    expect(formatCompactRange(10800, 15900)).toBe("约 10.8k–15.9k 步");
    expect(formatCompactRange(20000, 20000, true)).toBe("约 20k 步");
  });
});
