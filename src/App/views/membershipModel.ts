/**
 * 会员中心的纯函数与常量：档位顺序、周期文案、金额格式、日期与自然月顺延。
 * 与云端 `cloud/src/billing.rs` 的取整规则保持一致（金额一律整数分，界面上不做浮点运算）。
 */
import type { BillingOrder, MembershipPlan, MembershipStatus } from "../../api";

export const TIER_LABELS: Record<string, string> = {
  free: "Free",
  starter: "Starter",
  plus: "Plus",
  pro: "Pro",
  max: "Max",
  legacy_pro: "Legacy Pro",
  legacy_invite: "Legacy Invite",
};

export const TIER_SUBS: Record<string, string> = {
  free: "免费版",
  starter: "轻享版",
  plus: "个人版",
  pro: "畅享版",
  max: "专业版",
  legacy_pro: "历史 Pro",
  legacy_invite: "历史邀请档",
};

const TIER_BLURB: Record<string, string> = {
  free: "完整功能先用起来，只在容量上设限。",
  starter: "1–3 个任务，把手机上的刷步搬上云。",
  plus: "个人常用，多账号与 Webhook 通知。",
  pro: "多设备、多账号的云端重度用户。",
  max: "工作室批量托管，接近任务天花板。",
};

export function tierName(tier: string): string {
  return TIER_LABELS[tier] ?? tier;
}

export function tierSub(tier: string): string {
  return TIER_SUBS[tier] ?? "";
}

export function planBlurb(tier: string): string {
  return TIER_BLURB[tier] ?? "";
}

/** 档位高低：0 Free / 1 Starter / 2 Plus / 3 Pro / 4 Max；历史档按最高算，不参与购买比较。 */
export function tierRank(tier: string): number {
  return ["free", "starter", "plus", "pro", "max"].indexOf(tier);
}

export interface PeriodOption {
  months: number;
  label: string;
  short: string;
  discount: string | null;
}

export const PERIODS: PeriodOption[] = [
  { months: 1, label: "月付", short: "1 个月", discount: null },
  { months: 3, label: "季付", short: "3 个月", discount: "95 折" },
  { months: 6, label: "半年付", short: "6 个月", discount: "9 折" },
  { months: 12, label: "年付", short: "12 个月", discount: "8 折" },
];

export function periodOf(months: number): PeriodOption {
  return PERIODS.find((p) => p.months === months) ?? PERIODS[0];
}

/** 金额（分）→ `¥12.34` / `¥12.3` / `¥12`。负数加负号。 */
export function yuan(cents: number): string {
  const sign = cents < 0 ? "-" : "";
  const abs = Math.abs(cents);
  if (abs % 100 === 0) return `${sign}¥${abs / 100}`;
  if (abs % 10 === 0) return `${sign}¥${(abs / 100).toFixed(1)}`;
  return `${sign}¥${(abs / 100).toFixed(2)}`;
}

export function monthsLabel(months: number): string {
  if (months === 12) return "12 个月（年付）";
  if (months === 6) return "6 个月（半年付）";
  if (months === 3) return "3 个月（季付）";
  return "1 个月（月付）";
}

export function durationLabel(months: number, days: number): string {
  if (months > 0) return months === 1 ? "1 个月" : `${months} 个月`;
  return `${days} 天`;
}

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

/** 本地时间 `YYYY-MM-DD`。 */
export function fmtDate(ts: number): string {
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** 本地时间 `YYYY-MM-DD HH:mm`。 */
export function fmtDateTime(ts: number): string {
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** 距到期还有几天（向上取整，最小 0）。 */
export function daysLeft(expiry: number, nowSec = Date.now() / 1000): number {
  return Math.max(0, Math.ceil((expiry - nowSec) / 86_400));
}

/** 自然月顺延、月末截断（与云端 `billing::add_months` 同规则，按本地时区展示用）。 */
export function addMonths(tsSec: number, months: number): number {
  const d = new Date(tsSec * 1000);
  const day = d.getDate();
  d.setDate(1);
  d.setMonth(d.getMonth() + months);
  const last = new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();
  d.setDate(Math.min(day, last));
  return Math.floor(d.getTime() / 1000);
}

/** 未来到期的预计时间：当前有效订阅未过期则顺延，否则从现在起算。 */
export function projectedEnd(currentEnd: number | null | undefined, months: number, nowSec = Math.floor(Date.now() / 1000)): number {
  const base = currentEnd && currentEnd > nowSec ? currentEnd : nowSec;
  return addMonths(base, months);
}

export function orderStatusLabel(status: string): string {
  switch (status) {
    case "pending":
      return "待支付";
    case "partial":
      return "部分付款（待补差）";
    case "paid":
      return "已支付";
    case "cancelled":
      return "已关闭";
    case "expired":
      return "已过期";
    case "refunded":
      return "已退款";
    case "closed_refund_due":
      return "部分付款已关闭（待退款）";
    default:
      return status;
  }
}

/** 通知 / 会员卡上的来源文案。 */
export function sourceLabel(source: string | null | undefined): string {
  switch (source) {
    case "launch":
      return "首发赠送（老用户过渡）";
    case "grant":
      return "批量赠送 / 补偿";
    case "register":
      return "新用户注册赠送";
    case "purchase":
      return "购买";
    case "code":
      return "兑换码";
    case "referral":
      return "邀请奖励";
    case "compensation":
      return "故障补偿";
    case "renewal":
      return "续费回馈";
    default:
      return "免费版";
  }
}

/**
 * 把站内通知里的「订单 / 批次 / 兑换」来源归一成会员卡上的来源标签。
 * 云端 `subscription_source` 是 `purchase | grant | code | referral | compensation | legacy`；
 * 赠送批次再按 `source_ref`（`register_gift_*` / `launch_gift_*`）细分。
 */
export function membershipSource(status: MembershipStatus): string {
  const src = status.subscription_source;
  if (!src) return "free";
  if (src === "grant") {
    const r = status.subscription_source_ref ?? "";
    if (r.startsWith("register")) return "register";
    if (r.startsWith("launch")) return "launch";
    return "grant";
  }
  return src;
}

export function planOf(plans: MembershipPlan[], tier: string): MembershipPlan | undefined {
  return plans.find((p) => p.tier === tier);
}

/** 订单是否为待支付且尚未过期。 */
export function orderPending(order: BillingOrder, nowSec = Date.now() / 1000): boolean {
  return order.status === "pending" && order.expires_at > nowSec;
}

/**
 * 订单是否仍在误付认领窗口内（P3：待支付/已过期/已取消/部分付款；
 * 过期单可认领到过期后 7 天，partial 受补差截止时间约束；旧服务端无该字段时按过期后 7 天估算）。
 */
export function orderClaimable(order: BillingOrder, nowSec = Date.now() / 1000): boolean {
  if (!["pending", "expired", "cancelled", "partial"].includes(order.status)) return false;
  if (
    order.status === "partial" &&
    order.partial_deadline != null &&
    order.partial_deadline <= nowSec
  ) {
    return false;
  }
  const end = order.claim_window_ends_at ?? order.expires_at + 7 * 86400;
  if (end <= nowSec) return false;
  // partial 的补差截止时间可能早于认领窗口
  return order.status !== "partial" || order.partial_deadline == null || order.partial_deadline > nowSec;
}

/** 已支付订单是否仍在重复付款认领窗口内（到账后 7 天）。 */
export function orderDuplicateClaimable(order: BillingOrder, nowSec = Date.now() / 1000): boolean {
  if (order.status !== "paid") return false;
  const end = order.claim_window_ends_at ?? (order.paid_at ?? order.created_at) + 7 * 86400;
  return end > nowSec;
}

/** 首购资格：未用过，且本单是 1 个月。 */
export function firstEligible(status: MembershipStatus | null | undefined, months: number): boolean {
  return !!status && !status.first_purchase_used && months === 1;
}

/** 六位以内可读的“剩余 mm:ss”。 */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return `${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
}
