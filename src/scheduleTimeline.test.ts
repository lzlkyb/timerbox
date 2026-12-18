import { describe, expect, it } from "vitest";
import type { TaskConfig } from "./api";
import { dailySlots, splitNextRun } from "./scheduleTimeline";
import { defaultStepSettings } from "./zeppPlan";

function task(name: string, times: string[], weekdays = [5], enabled = true): TaskConfig {
  return {
    id: name, name, enabled, cloud: false, kind: "zepp-step", account_id: "acc-1", ...defaultStepSettings(), min_step: 0, max_step: 10000, verify: true,
    schedule: { times, weekdays, jitter_mins: 30 },
  };
}

describe("每日时间尺", () => {
  it("只显示当天启用的设定时间，并将同一分钟的任务合并", () => {
    const tasks = [
      task("早晚计划", ["20:30", "08:30", "08:30"]),
      task("早间计划", ["08:30"]),
      task("周末计划", ["10:00"], [0, 6]),
      task("暂停计划", ["18:00"], [5], false),
    ];
    expect(dailySlots(tasks, 5)).toEqual([
      { time: "08:30", minute: 510, names: ["早晚计划", "早间计划"] },
      { time: "20:30", minute: 1230, names: ["早晚计划"] },
    ]);
    expect(dailySlots(tasks, 6)).toEqual([{ time: "10:00", minute: 600, names: ["周末计划"] }]);
    expect(dailySlots(tasks, 4)).toEqual([]);
  });

  it("保留一天的边界时间，不绘制非法坐标", () => {
    const times = ["23:59", "00:00", "24:00", "12:60", "bad"];
    expect(dailySlots([task("边界", times)], 5).map(({ minute }) => minute)).toEqual([0, 1439]);
  });

  it("分离调度器标签的时分，未知标签直接交给界面显示", () => {
    expect(splitNextRun("20:30（3小时20分后）")).toEqual({ clock: "20:30", context: "今天 · 3小时20分后" });
    expect(splitNextRun("周日 00:00（2天后）")).toEqual({ clock: "00:00", context: "周日 · 2天后" });
    expect(splitNextRun("即将执行")).toBeNull();
    expect(splitNextRun("未设置执行时间")).toBeNull();
  });
});
