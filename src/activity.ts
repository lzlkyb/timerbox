import type { LastRun, RunRecord } from "./api";
import { accountResults } from "./accountResults";
import { checkinTone } from "./checkin";
import { runVerdict } from "./执行明细";

export function runState(run: Pick<LastRun, "checkin" | "results" | "success" | "failed">) {
  const { failed, pending } = runVerdict(run);
  if (failed || pending) return "attention";
  if (run.checkin) return checkinTone(run.checkin.outcome) === "ok" || run.checkin.outcome.code === "user-confirmed" ? "done" : "other";
  return run.success > 0 ? "done" : "other";
}

// 日期键只做日历运算，避开夏令时切换当天的 23 / 25 小时。
function offset(day: string, days: number) {
  const date = new Date(day + "T00:00:00Z");
  date.setUTCDate(date.getUTCDate() + days);
  return date.toISOString().slice(0, 10);
}

export function activity(logs: RunRecord[], today: string, period: number) {
  const days = Array.from({ length: period }, (_, i) => ({ day: offset(today, i - period + 1), count: 0, done: 0 }));
  const byDay = new Map(days.map(d => [d.day, d]));
  const successes = new Set<string>();
  let total = 0, cloud = 0, done = 0, attention = 0, lifetime = 0, cloudDone = false;
  let issue: RunRecord | undefined;
  let latest: RunRecord | undefined;
  const seen = new Set<string>();
  const receipts: RunRecord[] = [];
  for (const record of logs) {
    if (record.system_event || seen.has(record.id)) continue;
    seen.add(record.id);
    // 异地签到的业务日可能和本机回执日期相差一天，奖励不能按两个日期重复筛选。
    if (record.checkin && byDay.has(record.checkin.business_day)) receipts.push(record);
    const day = record.time.slice(0, 10);
    if (!day || day > today) continue;
    const state = runState(record);
    if (state === "done") {
      lifetime++;
      successes.add(day);
      if (record.trigger === "云端") cloudDone = true;
    }
    const bucket = byDay.get(day);
    if (!bucket) continue;
    if (!latest || latest.time < record.time) latest = record;
    bucket.count++;
    total++;
    if (record.trigger === "云端") cloud++;
    if (state === "done") { done++; bucket.done++; }
    if (state === "attention") {
      attention++;
      if (!issue || issue.time < record.time) issue = record;
    }
  }
  let streak = 0;
  while (successes.has(offset(today, -streak))) streak++;
  const rewards = new Map<string, number>();
  for (const group of accountResults(receipts, today, period)) {
    for (const [unit, value] of group.rewards) {
      const label = group.latest.checkin!.site + " · " + unit;
      if (value.week > 0) rewards.set(label, (rewards.get(label) ?? 0) + value.week);
    }
  }
  return { days, total, done, cloud, attention, issue, latest, streak, lifetime, cloudDone, rewards };
}
