import type { RunRecord, SiteConnection, TaskConfig } from "./api";
import { accountResults } from "./accountResults";
import { checkinLabel, checkinTone, type CheckinTone } from "./checkin";

/** 账号授权状态：只有真实拿到授权记录才判定 ok/expired，拿不到就标未知，不猜。 */
export type AccountAuth = "ok" | "expired" | "unknown";

export interface AccountUsageTask {
  id: string;
  name: string;
  runs: number;
}

export interface AccountUsageItem {
  key: string;
  label: string;
  historical: boolean;
  records: RunRecord[];
  latest: RunRecord;
  rewards: Map<string, { today: number; week: number }>;
  /** 当日执行次数（按回执业务日或记录日期归属今日） */
  todayRuns: number;
  /** 该账号在本机保留日志里的累计执行次数 */
  totalRuns: number;
  latestStatus: string;
  latestTone: CheckinTone;
  /** 相关任务（按日志归属同一账号的任务去重计数） */
  tasks: AccountUsageTask[];
  auth: AccountAuth;
  authLabel: string;
}

export interface UsageRewardSummary {
  site: string;
  unit: string;
  today: number;
  week: number;
}

export interface UsageSummary {
  accounts: number;
  todayRuns: number;
  totalRuns: number;
  /**
   * 按「平台 + 单位」分组汇总，绝不把不同平台的积分单位相加；
   * 同一平台的不同单位（积分 / 额度）也分开列。
   */
  rewards: UsageRewardSummary[];
}

function relatedTasks(records: RunRecord[], tasks: TaskConfig[] | undefined): AccountUsageTask[] {
  const names = new Map<string, string>();
  for (const task of tasks ?? []) names.set(task.id, task.name);
  const grouped = new Map<string, AccountUsageTask>();
  for (const record of records) {
    const id = record.task_id || "";
    const name = record.task_name?.trim() || names.get(id) || id || "未知任务";
    const key = id || "name:" + name;
    const item = grouped.get(key);
    if (item) item.runs += 1;
    else grouped.set(key, { id, name, runs: 1 });
  }
  return [...grouped.values()].sort((a, b) => b.runs - a.runs || a.name.localeCompare(b.name, "zh-CN"));
}

function authState(records: RunRecord[], connections: SiteConnection[] | undefined): { state: AccountAuth; label: string } {
  const ids = new Set<string>();
  for (const record of records) if (record.connection_id) ids.add(record.connection_id);
  if (!ids.size) return { state: "unknown", label: "未知" };
  const linked = (connections ?? []).filter(connection => ids.has(connection.id));
  if (!linked.length) return { state: "unknown", label: "未知（未找到授权记录）" };
  const taskIds = new Set(records.map(record => record.task_id).filter(Boolean));
  const expired = linked.some(connection =>
    connection.auth_state !== "ok" || connection.paused_tasks.some(id => taskIds.has(id)));
  return expired ? { state: "expired", label: "需重新授权" } : { state: "ok", label: "已授权" };
}

/**
 * 按账号聚合用量与成果：归属直接沿用 accountResults，保证账号页汇总、
 * 单账号筛选和日志筛选共用同一套账号归属。
 */
export function accountUsage(
  logs: RunRecord[],
  day: string,
  options: { tasks?: TaskConfig[]; connections?: SiteConnection[] } = {},
): AccountUsageItem[] {
  return accountResults(logs, day).map(group => {
    const outcome = group.latest.checkin!.outcome;
    const auth = authState(group.records, options.connections);
    return {
      ...group,
      todayRuns: group.records.filter(record =>
        record.checkin?.business_day === day || record.time.slice(0, 10) === day).length,
      totalRuns: group.records.length,
      latestStatus: checkinLabel(outcome),
      latestTone: checkinTone(outcome),
      tasks: relatedTasks(group.records, options.tasks),
      auth: auth.state,
      authLabel: auth.label,
    };
  });
}

/** 汇总给定账号（全部账号或筛选后的账号），同口径共用。 */
export function summarizeUsage(accounts: AccountUsageItem[]): UsageSummary {
  let todayRuns = 0;
  let totalRuns = 0;
  const rewards = new Map<string, UsageRewardSummary>();
  for (const account of accounts) {
    todayRuns += account.todayRuns;
    totalRuns += account.totalRuns;
    const site = account.latest.checkin?.site || "未知平台";
    for (const [unit, value] of account.rewards) {
      const key = JSON.stringify([site, unit]);
      const current = rewards.get(key);
      if (current) {
        current.today += value.today;
        current.week += value.week;
      } else {
        rewards.set(key, { site, unit, today: value.today, week: value.week });
      }
    }
  }
  return { accounts: accounts.length, todayRuns, totalRuns, rewards: [...rewards.values()] };
}
