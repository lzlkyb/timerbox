import type { RunRecord } from "./api";

export const workbuddyTemplate = (template: string) => template === "workbuddy-checkin" || template === "workbuddy-ai-checkin";

/** WorkBuddy 的任务名称和授权标签可以重复，只用回执里的账号标识判断身份。 */
export function checkinAccount(record: RunRecord) {
  const result = record.checkin;
  if (!result) return null;
  const account = result.account?.trim() ?? "";
  // 拿不到账号名称时只能按授权标识/原任务分开，避免把不同的未知账号并在一起。
  const workbuddy = workbuddyTemplate(result.template_id);
  const reference = result.template_id === "agentrouter.daily-login" && record.connection_id
    ? ["connection", record.connection_id]
    : workbuddy && result.receipt_account_key
    ? ["receipt", result.receipt_account_key]
    : workbuddy && !record.connection_id
    ? record.binding_id ? ["binding", record.binding_id] : ["legacy", record.task_id || record.id, account]
    : account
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
    group.historical = group.records.every(row => !row.connection_id && !row.binding_id && !row.checkin?.receipt_account_key);
  }
  return { groups, keys };
}

/** 记录 id → 账号资产分组键；供日志筛选按同一归属筛选。 */
export function accountKeys(logs: RunRecord[]) {
  return collect(logs).keys;
}

export function accountRewards(records: RunRecord[], day: string, period = 7) {
  const start = new Date(day + "T00:00:00Z");
  start.setUTCDate(start.getUTCDate() - period + 1);
  const weekStart = start.toISOString().slice(0, 10);
  const rewards = new Map<string, { today: number | null; week: number }>();
  const days = new Set<string>();
  for (const record of records) {
    const checkin = record.checkin;
    if (!checkin) continue;
    const usd = checkin.balance?.today_usd;
    const agent = ["agentrouter.daily-login", "agentrouter-audit-checkin", "agentrouter-claim-checkin"].includes(checkin.template_id);
    const reward = agent && usd != null ? { amount: usd, unit: "USD" } : checkin.balance?.reward;
    // 魔搭的已签到回执可以携带账单中实际到账的魔粒。
    const fromLedger = checkin.outcome.code === "already-checked-in" &&
      ((checkin.template_id === "modelscope-checkin" && reward?.unit === "魔粒") || (agent && usd != null));
    if ((checkin.outcome.code !== "checked-in" && !fromLedger) || checkin.balance?.delayed || !reward ||
      checkin.business_day < weekStart || checkin.business_day > day ||
      !Number.isFinite(reward.amount) || reward.amount < 0 || reward.amount > Number.MAX_SAFE_INTEGER) continue;
    // 每日签到的本地回执、云端补拉或重新授权后的重复回执可能重复；同一账号的同日同单位只计一次。
    const claim = JSON.stringify([checkin.business_day, reward.unit]);
    if (days.has(claim)) continue;
    days.add(claim);
    const total = rewards.get(reward.unit) ?? { today: null, week: 0 };
    if (checkin.business_day === day) total.today = reward.amount;
    total.week += reward.amount;
    rewards.set(reward.unit, total);
  }
  return rewards;
}

export function accountResults(logs: RunRecord[], day: string, period = 7) {
  const { groups } = collect(logs);
  return [...groups.values()].map(group => {
    group.records.sort((a, b) => b.time.localeCompare(a.time));
    const latest = group.records[0];
    return { ...group, label: checkinAccount(latest)!.label, latest, rewards: accountRewards(group.records, day, period) };
  }).sort((a, b) => a.key.localeCompare(b.key)).map((group, _, all) => {
    const peers = all.filter(other => other.label === group.label);
    return { ...group, label: group.label + (peers.length > 1 ? " · 账号 " + (peers.findIndex(other => other.key === group.key) + 1) : "") };
  });
}
