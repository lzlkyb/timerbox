import type { RunRecord } from "./api";

/** 账号归属以执行回执里的模板与账号名称为准：反复授权、换绑定或云端补拉都归到同一账号。 */
export function checkinAccount(record: RunRecord) {
  const result = record.checkin;
  if (!result) return null;
  const account = result.account?.trim() ?? "";
  // 拿不到账号名称时只能按授权标识/原任务分开，避免把不同的未知账号并在一起。
  const reference = account
    ? ["account", account]
    : record.connection_id ? ["connection", record.connection_id]
    : record.binding_id ? ["binding", record.binding_id]
    : ["legacy", record.task_id || record.id];
  return {
    key: JSON.stringify([result.template_id, ...reference]),
    label: result.site + " · " + (account || "账号未获取"),
    historical: reference[0] === "legacy",
  };
}

interface Group {
  key: string;
  label: string;
  historical: boolean;
  records: RunRecord[];
}

/** 建组并把每条记录映射到最终分组键：LogsView 筛选要与资产卡使用同一套账号归属。 */
function collect(logs: RunRecord[]) {
  const groups = new Map<string, Group>();
  const keys = new Map<string, string>();
  for (const record of logs) {
    const identity = checkinAccount(record);
    if (!identity) continue;
    const group = groups.get(identity.key);
    if (group) {
      if (!group.records.some(row => row.id === record.id)) group.records.push(record);
    } else {
      groups.set(identity.key, { key: identity.key, label: identity.label, historical: false, records: [record] });
    }
    keys.set(record.id, identity.key);
  }
  for (const group of groups.values()) {
    group.historical = group.records.every(row => !row.connection_id && !row.binding_id);
  }
  return { groups, keys };
}

/** 记录 id → 账号资产分组键；供日志筛选按同一归属筛选。 */
export function accountKeys(logs: RunRecord[]) {
  return collect(logs).keys;
}

export function accountResults(logs: RunRecord[], day: string, period = 7) {
  const { groups } = collect(logs);
  const start = new Date(day + "T00:00:00Z");
  start.setUTCDate(start.getUTCDate() - period + 1);
  const weekStart = start.toISOString().slice(0, 10);
  return [...groups.values()].map(group => {
    group.records.sort((a, b) => b.time.localeCompare(a.time));
    const latest = group.records[0];
    const rewards = new Map<string, { today: number; week: number }>();
    const days = new Set<string>();
    for (const record of group.records) {
      const checkin = record.checkin!;
      const reward = checkin.balance?.reward;
      if (checkin.outcome.code !== "checked-in" || checkin.balance?.delayed || !reward ||
        !Number.isFinite(reward.amount) || reward.amount < 0 || reward.amount > Number.MAX_SAFE_INTEGER) continue;
      // 每日签到的本地回执、云端补拉或重新授权后的重复回执可能重复；按账号、业务日和单位只计一次。
      const claim = JSON.stringify([checkin.business_day, reward.unit]);
      if (days.has(claim)) continue;
      days.add(claim);
      const total = rewards.get(reward.unit) ?? { today: 0, week: 0 };
      if (checkin.business_day === day) total.today += reward.amount;
      if (checkin.business_day >= weekStart && checkin.business_day <= day) total.week += reward.amount;
      rewards.set(reward.unit, total);
    }
    return { ...group, label: checkinAccount(latest)!.label, latest, rewards };
  }).sort((a, b) => a.key.localeCompare(b.key)).map((group, _, all) => {
    const peers = all.filter(other => other.label === group.label);
    return { ...group, label: group.label + (peers.length > 1 ? " · 账号 " + (peers.findIndex(other => other.key === group.key) + 1) : "") };
  });
}
