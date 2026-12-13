import { describe, expect, it } from "vitest";
import type { UpdateActivity } from "../api";
import { blockerOf, safetyChecking, safetyUnknown } from "./activity";

const busy = (state: UpdateActivity["state"], task: string) => ({ state, task }) as UpdateActivity;

describe("安装前的阻挡判定", () => {
  it("空闲时没有阻挡", () => {
    const safety = { state: "known", activity: busy("idle", "") } as const;
    expect(blockerOf(safety, null)).toBeNull();
  });

  it("有任务在跑时如实报出来", () => {
    const safety = { state: "known", activity: busy("zepp", "每日刷步") } as const;
    expect(blockerOf(safety, null)).toEqual({ kind: "zepp", task: "每日刷步" });
  });

  // 被后端当场拒过的那条最具体：它是锁底下判的，不是几秒前的轮询快照
  it("后端刚拒绝过时，以拒绝的那条为准", () => {
    const safety = { state: "known", activity: busy("idle", "") } as const;
    expect(blockerOf(safety, { kind: "checkin", task: "每日签到" })).toEqual({
      kind: "checkin",
      task: "每日签到",
    });
  });

  // 读不到 ≠ 空闲，也 ≠ 有任务。当成空闲，用户点了会被拒；当成有任务，
  // 按钮会永远停在「仍要更新」，其实根本没有东西在跑。
  it("读不到状态时不产生阻挡，但由单独一档表达", () => {
    expect(blockerOf({ state: "unknown" }, null)).toBeNull();
    expect(safetyUnknown({ state: "unknown" })).toBe(true);
    expect(safetyUnknown({ state: "known", activity: busy("idle", "") })).toBe(false);
  });

  it("还在查的时候不给出任何结论", () => {
    expect(blockerOf({ state: "checking" }, null)).toBeNull();
    expect(safetyChecking({ state: "checking" })).toBe(true);
    expect(safetyChecking({ state: "unknown" })).toBe(false);
  });
});
