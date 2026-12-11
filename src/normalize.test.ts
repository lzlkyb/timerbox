import { describe, expect, it } from "vitest";
import type { AppConfig, TaskConfig } from "./api";
import { GAP_LIMIT, JITTER_LIMIT, STEP_LIMIT, normalizeConfig } from "./normalize";

function task(over: Partial<TaskConfig> = {}): TaskConfig {
  return {
    id: "zepp-step",
    name: "刷步",
    kind: "zepp-step",
    enabled: true,
    schedule: { times: ["08:30"], weekdays: [], jitter_mins: 10 },
    min_step: 18000,
    max_step: 25000,
    verify: true,
    ...over,
  };
}

function config(over: Partial<AppConfig> = {}): AppConfig {
  return {
    schema: 2,
    accounts: [],
    tasks: [task()],
    sleep_gap_secs: 15,
    autostart: true,
    ...over,
  };
}

describe("normalizeConfig", () => {
  it("反向区间自动交换而不是报错", () => {
    // 用户先填大后填小是很自然的事，静默交换比拒绝保存更友好
    const out = normalizeConfig(config({ tasks: [task({ min_step: 30000, max_step: 20000 })] }));
    expect(out.tasks[0].min_step).toBe(20000);
    expect(out.tasks[0].max_step).toBe(30000);
  });

  it("步数超过上限被钳到 STEP_LIMIT", () => {
    const out = normalizeConfig(
      config({ tasks: [task({ min_step: 1, max_step: 9_999_999 })] })
    );
    expect(out.tasks[0].max_step).toBe(STEP_LIMIT);
    expect(out.tasks[0].min_step).toBe(1);
  });

  it("NaN 与 Infinity 回落默认值，不会写进 NaN", () => {
    const out = normalizeConfig(
      config({ tasks: [task({ min_step: Number.NaN, max_step: Number.POSITIVE_INFINITY })] })
    );
    // clamp 的 fallback 分别是 18000 / 25000
    expect(out.tasks[0].min_step).toBe(18000);
    expect(out.tasks[0].max_step).toBe(25000);
    expect(Number.isFinite(out.tasks[0].max_step)).toBe(true);
  });

  it("星期全空退回每天，避免配成永不执行", () => {
    const out = normalizeConfig(config({ tasks: [task({ schedule: { times: ["08:00"], weekdays: [], jitter_mins: 0 } })] }));
    expect(out.tasks[0].schedule.weekdays).toEqual([0, 1, 2, 3, 4, 5, 6]);
  });

  it("星期去重、排序并剔除越界值", () => {
    const out = normalizeConfig(
      config({
        tasks: [task({ schedule: { times: ["08:00"], weekdays: [5, 1, 5, 9, -1], jitter_mins: 0 } })],
      })
    );
    expect(out.tasks[0].schedule.weekdays).toEqual([1, 5]);
  });

  it("抖动超过上限被钳制", () => {
    const out = normalizeConfig(
      config({ tasks: [task({ schedule: { times: ["08:00"], weekdays: [], jitter_mins: 999 } })] })
    );
    expect(out.tasks[0].schedule.jitter_mins).toBe(JITTER_LIMIT);
  });

  it("账号间隔超过上限被钳制，负数归零", () => {
    expect(normalizeConfig(config({ sleep_gap_secs: 999_999 })).sleep_gap_secs).toBe(GAP_LIMIT);
    expect(normalizeConfig(config({ sleep_gap_secs: -50 })).sleep_gap_secs).toBe(0);
  });

  it("不改动时间点本身（含非 5 倍数分钟）", () => {
    // 12:39 / 22:49 是历史配置里真实存在的值，规整它们等于篡改用户配置
    const times = ["08:30", "12:39", "22:49"];
    const out = normalizeConfig(
      config({ tasks: [task({ schedule: { times, weekdays: [], jitter_mins: 0 } })] })
    );
    expect(out.tasks[0].schedule.times).toEqual(times);
  });

  it("多个任务各自独立规范化", () => {
    const out = normalizeConfig(
      config({
        tasks: [
          task({ id: "a", min_step: 500, max_step: 900 }),
          task({ id: "b", min_step: 90000, max_step: 80000 }),
        ],
      })
    );
    expect(out.tasks[0].max_step).toBe(900);
    // 第二个任务反向，应交换而不是沿用第一个任务的钳制结果
    expect(out.tasks[1].min_step).toBe(80000);
    expect(out.tasks[1].max_step).toBe(90000);
  });
});