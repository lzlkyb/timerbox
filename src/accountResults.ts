import type { RunRecord } from "./api";

/** 历史归属只读执行时保存的标识；当前计划可能已经换过授权。 */
export function checkinAccount(record: RunRecord) {
  const result = record.checkin;
  if (!result) return null;
  const reference = record.connection_id ? ["connection", record.connection_id]
    : record.binding_id ? ["binding", record.binding_id]
    : ["legacy", record.task_id || record.id, result.account];
  return {
    key: JSON.stringify([result.template_id, ...reference]),
    label: result.site + " · " + (result.account || "账号未获取"),
    historical: reference[0] === "legacy",
  };
}

export function accountResults(logs: RunRecord[], day: string) {
  const groups = new Map<string, { key: string; label: string; historical: boolean; records: RunRecord[] }>();
  for (const record of logs) {
    const identity = checkinAccount(record);
    if (!identity) continue;
    const group = groups.get(identity.key);
    if (group) {
      if (!group.records.some(row => row.id === record.id)) group.records.push(record);
    } else groups.set(identity.key, { ...identity, records: [record] });
  }
  const start = new Date(day + "T00:00:00Z");
  start.setUTCDate(start.getUTCDate() - 6);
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
      // 每日签到的本地回执与云端补拉可能重复；按账号、业务日和单位只计一次。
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
