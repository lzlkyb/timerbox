import { expect, it } from "vitest";
import { accountResults, checkinAccount } from "./accountResults";
import type { RunRecord } from "./api";

const record: RunRecord = {
  id: "r1", task_id: "task", task_name: "工作账号", binding_id: "b1", time: "2026-12-17 10:00:00",
  trigger: "云端", results: [], success: 1, failed: 0,
  checkin: { site: "WorkBuddy", template_id: "workbuddy-checkin", template_version: 1, adapter_version: "1",
    login_method: "api", account: "相同昵称", business_day: "2026-12-17", elapsed_ms: 1,
    outcome: { code: "checked-in", receipt: "ok" }, balance: { reward: { amount: 100, unit: "积分" } } },
};

it("相同昵称按执行时的绑定隔离，旧日志不会猜测为当前账号", () => {
  const other = { ...record, id: "r2", binding_id: "b2" };
  const legacy = { ...record, id: "old", binding_id: undefined };
  const groups = accountResults([record, other, legacy], "2026-12-17");
  expect(groups).toHaveLength(3);
  expect(new Set(groups.map(group => group.label)).size).toBe(3);
  expect(groups.every(group => group.rewards.get("积分")?.today === 100)).toBe(true);
  expect(checkinAccount(legacy)?.historical).toBe(true);
  expect(checkinAccount(record)?.key).not.toBe(checkinAccount(other)?.key);
});

it("重复回执和已签记录不重复加奖励，跨日只计近七天", () => {
  const old = { ...record, id: "old", time: "2026-12-10 10:00:00", checkin: { ...record.checkin!, business_day: "2026-12-10" } };
  const already = { ...record, id: "already", time: "2026-12-17 11:00:00", checkin: { ...record.checkin!, outcome: { code: "already-checked-in" as const, evidence: "已签" } } };
  const [group] = accountResults([record, { ...record, id: "duplicate" }, old, already], "2026-12-17");
  expect(group.rewards.get("积分")).toEqual({ today: 100, week: 100 });
  expect(group.latest.id).toBe("already");
});
