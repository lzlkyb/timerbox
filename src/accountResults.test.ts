import { expect, it } from "vitest";
import { accountKeys, accountResults, checkinAccount } from "./accountResults";
import type { RunRecord } from "./api";

const record: RunRecord = {
  id: "r1", task_id: "task", task_name: "工作账号", binding_id: "b1", time: "2026-12-17 10:00:00",
  trigger: "云端", results: [], success: 1, failed: 0,
  checkin: { site: "WorkBuddy", template_id: "workbuddy-checkin", template_version: 1, adapter_version: "1",
    login_method: "api", account: "相同昵称", business_day: "2026-12-17", elapsed_ms: 1,
    receipt_account_key: "workbuddy:" + "a".repeat(64),
    outcome: { code: "checked-in", receipt: "ok" }, balance: { reward: { amount: 100, unit: "积分" } } },
};

it("同一账号反复授权、换绑定或云端补拉都归为一行", () => {
  const binding = { ...record, id: "r2", binding_id: "b2" };
  const legacy = { ...record, id: "old", binding_id: undefined, checkin: { ...record.checkin!, receipt_account_key: undefined } };
  const cloud = { ...record, id: "cloud-1", trigger: "云端", binding_id: undefined, time: "2026-12-17 10:05:00" };
  const logs = [record, binding, legacy, cloud];
  const groups = accountResults(logs, "2026-12-17");
  expect(groups).toHaveLength(2);
  const active = groups.find(group => !group.historical)!;
  expect(active.label).toContain("WorkBuddy · 相同昵称");
  expect(active.records.map(row => row.id)).toEqual(["cloud-1", "r1", "r2"]);
  expect(groups.find(group => group.historical)?.records).toEqual([legacy]);
  expect(new Set(logs.map(row => checkinAccount(row)!.key)).size).toBe(2);
  // 重复授权回执不重复计奖
  expect(active.rewards.get("积分")).toEqual({ today: 100, week: 100 });
  // 日志筛选用同一归属
  expect(accountKeys(logs).get("cloud-1")).toBe(active.key);
});

it("不同账号身份或不同模板分别成组，同名账号自动加序号", () => {
  const otherAccount = { ...record, id: "r2", checkin: { ...record.checkin!, receipt_account_key: "workbuddy:" + "b".repeat(64) } };
  const otherTemplate = { ...record, id: "r3", checkin: { ...record.checkin!, template_id: "workbuddy-ai-checkin", receipt_account_key: "workbuddy-ai:" + "a".repeat(64) } };
  const groups = accountResults([record, otherAccount, otherTemplate], "2026-12-17");
  expect(groups).toHaveLength(3);
  expect(new Set(groups.map(group => group.label)).size).toBe(3);
  expect(groups.every(group => group.rewards.get("积分")?.today === 100)).toBe(true);
});

it("没有账号名称的旧记录单独保留并标记历史记录", () => {
  const legacy = { ...record, id: "old", binding_id: undefined, checkin: { ...record.checkin!, account: "", receipt_account_key: undefined } };
  const [group] = accountResults([legacy], "2026-12-17");
  expect(group.historical).toBe(true);
  expect(group.label).toBe("WorkBuddy · 账号未获取");
});

it("重复回执和已签记录不重复加奖励，跨日只计近七天", () => {
  const old = { ...record, id: "old", time: "2026-12-10 10:00:00", checkin: { ...record.checkin!, business_day: "2026-12-10" } };
  const already = { ...record, id: "already", time: "2026-12-17 11:00:00", checkin: { ...record.checkin!, outcome: { code: "already-checked-in" as const, evidence: "已签" } } };
  const [group] = accountResults([record, { ...record, id: "duplicate" }, old, already], "2026-12-17");
  expect(group.rewards.get("积分")).toEqual({ today: 100, week: 100 });
  expect(group.latest.id).toBe("already");
});

it("延迟到账不算零奖励，近七天按业务日排除范围外和未来记录", () => {
  const day = "2026-12-17";
  const logs = ["11", "10", "17", "18"].map(d => ({ ...record, id: d,
    checkin: { ...record.checkin!, business_day: "2026-12-" + d, balance: { ...record.checkin!.balance, delayed: d === "17" } } }));
  expect(accountResults(logs, day)[0].rewards.get("积分")).toEqual({ today: null, week: 100 });
});

it("魔搭已签到回读的魔粒按到账日展示，同一天只计一次", () => {
  const ledger: RunRecord = { ...record, checkin: { ...record.checkin!, site: "魔搭 ModelScope", template_id: "modelscope-checkin",
    outcome: { code: "already-checked-in", evidence: "当日签到流水" },
    receipt_account_key: undefined, balance: { reward: { amount: 200, unit: "魔粒" } } } };
  const [group] = accountResults([ledger, { ...ledger, id: "r2" }], "2026-12-17");
  expect(group.rewards.get("魔粒")).toEqual({ today: 200, week: 200 });
});
