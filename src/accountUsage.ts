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
  /** 平台展示名（签到类取回执站点，刷步类固定 Zepp Life） */
  site: string;
  historical: boolean;
  records: RunRecord[];
  latest: RunRecord;
  rewards: ReturnType<typeof accountResults>[number]["rewards"];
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
  today: number | null;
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
/**
 * 刷步 / Zepp 类记录没有 checkin 回执，按 results 里的账号标签单独归组，
 * 让「我的账号资产」也能看到这部分任务的今日与累计执行次数（余额与积分标未知）。
 */
function zeppUsage(logs: RunRecord[], day: string, options: { tasks?: TaskConfig[] }): AccountUsageItem[] {
  const groups = new Map<string, { key: string; label: string; records: RunRecord[] }>();
  for (const record of logs) {
    if (record.checkin || record.results.length === 0) continue;
    const user = record.results.map(row => row.user?.trim() ?? "").find(Boolean) || record.task_name?.trim() || "未知账号";
    const key = JSON.stringify(["zepp", user]);
    const group = groups.get(key);
    if (group) {
      if (!group.records.some(row => row.id === record.id)) group.records.push(record);
    } else {
      groups.set(key, { key, label: "Zepp Life · " + user, records: [record] });
    }
  }
  return [...groups.values()].map(group => {
    group.records.sort((a, b) => b.time.localeCompare(a.time));
    const latest = group.records[0];
    const last = latest.results[latest.results.length - 1];
    const ok = last ? last.success : latest.failed === 0;
    return {
      ...group,
      site: "Zepp Life",
      historical: false,
      latest,
      rewards: new Map(),
      todayRuns: group.records.filter(record => record.time.slice(0, 10) === day).length,
      totalRuns: group.records.length,
      latestStatus: ok ? "成功" : "失败",
      latestTone: ok ? "ok" : "warn",
      tasks: relatedTasks(group.records, options.tasks),
      auth: "unknown",
      authLabel: "未知",
    } satisfies AccountUsageItem;
  });
}

export function accountUsage(
  logs: RunRecord[],
  day: string,
  options: { tasks?: TaskConfig[]; connections?: SiteConnection[] } = {},
): AccountUsageItem[] {
  const checkinItems: AccountUsageItem[] = accountResults(logs, day).map(group => {
    const outcome = group.latest.checkin!.outcome;
    const auth = authState(group.records, options.connections);
    return {
      ...group,
      site: group.latest.checkin!.site,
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
  return [...checkinItems, ...zeppUsage(logs, day, options)];
}

/** 汇总给定账号（全部账号或筛选后的账号），同口径共用。 */
export function summarizeUsage(accounts: AccountUsageItem[]): UsageSummary {
  let todayRuns = 0;
  let totalRuns = 0;
  const rewards = new Map<string, UsageRewardSummary>();
  for (const account of accounts) {
    todayRuns += account.todayRuns;
    totalRuns += account.totalRuns;
    const site = account.site;
    for (const [unit, value] of account.rewards) {
      const key = JSON.stringify([site, unit]);
      const current = rewards.get(key);
      if (current) {
        if (value.today !== null) current.today = (current.today ?? 0) + value.today;
        current.week += value.week;
      } else {
        rewards.set(key, { site, unit, today: value.today, week: value.week });
      }
    }
  }
  return { accounts: accounts.length, todayRuns, totalRuns, rewards: [...rewards.values()] };
}
