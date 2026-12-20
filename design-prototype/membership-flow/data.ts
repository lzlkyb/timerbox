// 会员设计稿的套餐与价格数据：与 docs/云端付费会员制方案.md §3 与 cloud/src/membership.rs 对齐。
// 金额一律用整数分，不在界面做浮点运算。

export type Tier = "free" | "starter" | "plus" | "pro" | "max";

export interface Plan {
  tier: Tier;
  name: string;
  subtitle: string;
  /** 月付原价，单位：分 */
  monthly: number;
  tasks: number;
  accounts: number;
  devices: number;
  runs: number;
  retention: number;
  webhook: boolean;
  batch: boolean;
  supportHours: number;
  /** 首购特价（仅首单月付），单位：分 */
  first?: number;
  blurb: string;
  featured?: boolean;
}

export const PLANS: Plan[] = [
  {
    tier: "free", name: "Free", subtitle: "免费版", monthly: 0,
    tasks: 1, accounts: 3, devices: 1, runs: 30, retention: 7,
    webhook: false, batch: false, supportHours: 0,
    blurb: "完整功能先用起来，只在容量上设限。",
  },
  {
    tier: "starter", name: "Starter", subtitle: "轻享版", monthly: 390,
    tasks: 5, accounts: 8, devices: 1, runs: 80, retention: 15,
    webhook: false, batch: false, supportHours: 0, first: 99,
    blurb: "1–3 个任务，把手机上的刷步搬上云。",
  },
  {
    tier: "plus", name: "Plus", subtitle: "个人版", monthly: 690,
    tasks: 15, accounts: 20, devices: 3, runs: 200, retention: 30,
    webhook: true, batch: true, supportHours: 48, first: 190,
    blurb: "个人常用，多账号与 Webhook 通知。", featured: true,
  },
  {
    tier: "pro", name: "Pro", subtitle: "畅享版", monthly: 1290,
    tasks: 40, accounts: 50, devices: 5, runs: 400, retention: 60,
    webhook: true, batch: true, supportHours: 24, first: 390,
    blurb: "多设备、多账号的云端重度用户。",
  },
  {
    tier: "max", name: "Max", subtitle: "专业版", monthly: 2490,
    tasks: 100, accounts: 100, devices: 10, runs: 800, retention: 90,
    webhook: true, batch: true, supportHours: 12, first: 690,
    blurb: "工作室批量托管，接近任务天花板。",
  },
];

export const PAID_TIERS: Tier[] = ["starter", "plus", "pro", "max"];

export function planOf(tier: Tier): Plan {
  return PLANS.find((p) => p.tier === tier)!;
}

export function tierRank(tier: Tier): number {
  return ["free", "starter", "plus", "pro", "max"].indexOf(tier);
}

export interface Period {
  months: number;
  label: string;
  short: string;
  discount: string | null;
}

export const PERIODS: Period[] = [
  { months: 1, label: "月付", short: "1 个月", discount: null },
  { months: 3, label: "季付", short: "3 个月", discount: "95 折" },
  { months: 6, label: "半年付", short: "6 个月", discount: "9 折" },
  { months: 12, label: "年付", short: "12 个月", discount: "8 折" },
];

export function periodOf(months: number): Period {
  return PERIODS.find((p) => p.months === months) ?? PERIODS[0];
}

/** 与 cloud/src/billing.rs::period_price_cents 相同的取整规则（四舍五入到分）。 */
export function periodPrice(plan: Plan, months: number): number {
  if (plan.monthly === 0) return 0;
  if (months === 1) return plan.monthly;
  const pct = months === 3 ? 95 : months === 6 ? 90 : 80;
  return Math.floor((plan.monthly * months * pct + 50) / 100);
}

export function yuan(cents: number): string {
  if (cents % 100 === 0) return "¥" + cents / 100;
  if (cents % 10 === 0) return "¥" + (cents / 100).toFixed(1);
  return "¥" + (cents / 100).toFixed(2);
}

export function addMonths(ts: number, months: number): number {
  const d = new Date(ts);
  const day = d.getDate();
  d.setDate(1);
  d.setMonth(d.getMonth() + months);
  const last = new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();
  d.setDate(Math.min(day, last));
  return d.getTime();
}

export function addDays(ts: number, days: number): number {
  return ts + days * 86_400_000;
}

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

export function fmtDateTime(ts: number): string {
  const d = new Date(ts);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fmtDate(ts: number): string {
  const d = new Date(ts);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

export function fmtTime(ts: number): string {
  const d = new Date(ts);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function randomHex(bytes: number): string {
  const buf = new Uint8Array(bytes);
  crypto.getRandomValues(buf);
  return [...buf].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export function orderNo(): string {
  return "TB" + randomHex(12).toUpperCase();
}

export function monthsLabel(months: number): string {
  return months === 12 ? "12 个月（年付）" : months === 6 ? "6 个月（半年付）" : months === 3 ? "3 个月（季付）" : "1 个月（月付）";
}

/** 到期剩余描述：用于卡片与提醒文案。 */
export function daysLeft(expiry: number, now = Date.now()): number {
  return Math.ceil((expiry - now) / 86_400_000);
}
