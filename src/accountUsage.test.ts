import { expect, it } from "vitest";
import { checkinLabel } from "./checkin";
import { accountUsage, summarizeUsage } from "./accountUsage";
import type { RunRecord, SiteConnection, TaskConfig } from "./api";

function run(id: string, account: string, site: string, template: string, day: string, extra: Partial<RunRecord> = {}): RunRecord {
  return {
    id, task_id: "task-a", task_name: "工作账号", time: day + " 10:00:00", trigger: "云端",
    results: [], success: 1, failed: 0,
    checkin: {
      site, template_id: template, template_version: 1, adapter_version: "1", login_method: "api",
      account, business_day: day, elapsed_ms: 1,
      receipt_account_key: template === "workbuddy-checkin" ? "workbuddy:" + (account === "账号甲" ? "a" : "b").repeat(64) : undefined,
      outcome: { code: "checked-in", receipt: "ok" },
    },
    ...extra,
  };
}

it("两账号各跑 3 次：合计 6 次，单账号筛选为 3 次", () => {
  const logs = [
    run("a1", "账号甲", "WorkBuddy", "workbuddy-checkin", "2026-12-17"),
    run("a2", "账号甲", "WorkBuddy", "workbuddy-checkin", "2026-12-17", { time: "2026-12-17 11:00:00" }),
    run("a3", "账号甲", "WorkBuddy", "workbuddy-checkin", "2026-12-17", { time: "2026-12-17 12:00:00" }),
    run("b1", "账号乙", "WorkBuddy", "workbuddy-checkin", "2026-12-17", { time: "2026-12-17 10:00:01" }),
    run("b2", "账号乙", "WorkBuddy", "workbuddy-checkin", "2026-12-17", { time: "2026-12-17 11:00:01" }),
    run("b3", "账号乙", "WorkBuddy", "workbuddy-checkin", "2026-12-17", { time: "2026-12-17 12:00:01" }),
  ];
  const usage = accountUsage(logs, "2026-12-17", { tasks: [{ id: "task-a", name: "工作账号" } as TaskConfig] });
  expect(usage).toHaveLength(2);
  expect(usage.map(item => item.todayRuns)).toEqual([3, 3]);
  expect(usage.map(item => item.totalRuns)).toEqual([3, 3]);
  const summary = summarizeUsage(usage);
  expect(summary.accounts).toBe(2);
  expect(summary.todayRuns).toBe(6);
  expect(summary.totalRuns).toBe(6);
  // 单账号筛选：沿用同一套数据归属
  const single = summarizeUsage(usage.filter(item => item.key === usage[0].key));
  expect(single.accounts).toBe(1);
  expect(single.todayRuns).toBe(3);
  expect(single.totalRuns).toBe(3);
});

it("不同平台的积分单位分别汇总，不相加", () => {
  const reward = (amount: number, unit: "积分" | "额度") => ({ reward: { amount, unit } });
  const logs = [
    { ...run("w", "账号甲", "WorkBuddy", "workbuddy-checkin", "2026-12-17"), checkin: { ...run("w", "账号甲", "WorkBuddy", "workbuddy-checkin", "2026-12-17").checkin!, balance: reward(100, "积分") } },
    { ...run("o", "账号乙", "OtherSite", "other-checkin", "2026-12-17"), checkin: { ...run("o", "账号乙", "OtherSite", "other-checkin", "2026-12-17").checkin!, balance: reward(50, "积分") } },
  ];
  const summary = summarizeUsage(accountUsage(logs, "2026-12-17"));
  expect(summary.rewards).toEqual(expect.arrayContaining([
    { site: "WorkBuddy", unit: "积分", today: 100, week: 100 },
    { site: "OtherSite", unit: "积分", today: 50, week: 50 },
  ]));
  expect(summary.rewards).toHaveLength(2);
});

it("刷步类记录也按账号归组：次数照常统计，余额与授权标未知", () => {
  const day = "2026-12-17";
  const result = (user: string, success: boolean) => ({
    user, success, step: null, cloud_step: null, device: "", message: success ? "ok" : "失败",
    elapsed_ms: 1, from_cache: false, skipped: false,
  });
  const logs: RunRecord[] = [
    {
      id: "z1", task_id: "task-z", task_name: "刷步", time: day + " 08:00:00", trigger: "本机",
      results: [result("138****0000", true)], success: 1, failed: 0,
    },
    {
      id: "z2", task_id: "task-z", task_name: "刷步", time: "2026-12-16 08:00:00", trigger: "本机",
      results: [result("138****0000", false)], success: 0, failed: 1,
    },
  ];
  const usage = accountUsage(logs, day, { tasks: [{ id: "task-z", name: "刷步" } as TaskConfig] });
  expect(usage).toHaveLength(1);
  const [item] = usage;
  expect(item.site).toBe("Zepp Life");
  expect(item.label).toContain("138****0000");
  expect(item.todayRuns).toBe(1);
  expect(item.totalRuns).toBe(2);
  expect(item.latestStatus).toBe("成功");
  expect(item.auth).toBe("unknown");
  expect(item.rewards.size).toBe(0);
  expect(item.tasks.map(task => [task.name, task.runs])).toEqual([["刷步", 2]]);
  expect(summarizeUsage(usage).totalRuns).toBe(2);
});

it("缺失积分不回退为 0：usage 里不捏造余额，最近结果、相关任务和授权状态按回执归属", () => {
  const day = "2026-12-17";
  const records: RunRecord[] = [
    run("r1", "账号甲", "WorkBuddy", "workbuddy-checkin", day, {
      task_id: "task-a", task_name: "工作账号", connection_id: "c1",
      checkin: { ...run("r1", "账号甲", "WorkBuddy", "workbuddy-checkin", day).checkin!, outcome: { code: "needs-auth", reason: "会话过期" } },
    }),
    run("r2", "账号甲", "WorkBuddy", "workbuddy-checkin", day, {
      task_id: "task-b", task_name: "备用任务", connection_id: "c1", time: day + " 09:00:00",
    }),
  ];
  const connections: SiteConnection[] = [{
    id: "c1", template: "workbuddy-checkin", login_method: "api", account_label: "账号甲",
    auth_state: "needs-auth", paused_tasks: ["task-a"],
  }];
  const [item] = accountUsage(records, day, { connections, tasks: [{ id: "task-a", name: "工作账号" } as TaskConfig] });
  expect(item.latest.id).toBe("r1");
  expect(item.latestStatus).toBe(checkinLabel({ code: "needs-auth", reason: "会话过期" }));
  expect(item.auth).toBe("expired");
  expect(item.authLabel).toBe("需重新授权");
  expect(item.tasks.map(task => [task.name, task.runs]).sort()).toEqual([["工作账号", 1], ["备用任务", 1]].sort());
  expect(item.records.every(record => !record.checkin?.balance?.credits)).toBe(true);
  expect(item.todayRuns).toBe(2);

  // 没有授权记录时标未知，不猜成已授权
  const [unknown] = accountUsage(records.map(record => ({ ...record, connection_id: null })), day);
  expect(unknown.auth).toBe("unknown");
  expect(unknown.authLabel).toBe("未知");
});
