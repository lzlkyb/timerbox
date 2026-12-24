/**
 * 会员中心的纯函数与常量：档位顺序、周期文案、金额格式、日期与自然月顺延。
 * 与云端 `cloud/src/billing.rs` 的取整规则保持一致（金额一律整数分，界面上不做浮点运算）。
 */
import type { BillingOrder, MembershipPlan, MembershipStatus } from "../../api";

/** 会员中心分区：概览（会员卡 + 用量）/ 套餐比较 / 订单记录 / 推荐有礼 */
export type MembershipTab = "overview" | "plans" | "orders" | "referral";

export type RenewalQuote = { tier: string; cents: number; periodEnd: number };

/**
 * 打开会员中心时直接落到哪：
 * 分区名、直接弹出「兑换会员码」/「通知记录」、或「一键续费」（打开后按当前档月付价下单）。
 */
export type MembershipOpenTarget = MembershipTab | "redeem" | "notices" | RenewalQuote;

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

/** 徽标图标名：组件层映射到 lucide 图标，纯函数里只存名字，便于单测。 */
export type BadgeIcon = "cloud" | "crown" | "gem" | "sparkles" | "alert";

/**
 * 档位徽章的短名与图标：顶栏胶囊、窄窗角标、会员卡 36px 方块与套餐比较共用。
 * - 历史档不参与尊贵阶梯，统一中性灰（见 tier-badge.css）且不带图标，短名去掉 Legacy 前缀：
 *   legacy_pro → Pro、legacy_invite → 邀请版（与在售档的「轻享 / 个人 / 畅享 / 专业版」同一中文口径）；
 * - 会员卡方块与胶囊同源：胶囊 icon 可为空（Starter / 历史档），方块 emblem 始终有图标。
 */
const TIER_ART: Record<string, { label: string; icon: BadgeIcon | null; emblem: BadgeIcon }> = {
  free: { label: "Free", icon: null, emblem: "cloud" },
  starter: { label: "Starter", icon: null, emblem: "cloud" },
  plus: { label: "Plus", icon: "crown", emblem: "crown" },
  pro: { label: "Pro", icon: "gem", emblem: "gem" },
  max: { label: "Max", icon: "sparkles", emblem: "sparkles" },
  legacy_pro: { label: "Pro", icon: null, emblem: "cloud" },
  legacy_invite: { label: "邀请版", icon: null, emblem: "cloud" },
};

const FALLBACK_ART = { label: "", icon: null as BadgeIcon | null, emblem: "cloud" as BadgeIcon };

/** 档位对应的徽标短名与图标；未知档位回落为无图标的中性徽标。 */
export function tierArt(tier: string): { label: string; icon: BadgeIcon | null; emblem: BadgeIcon } {
  return TIER_ART[tier] ?? { ...FALLBACK_ART, label: tier };
}

/** 历史档来自 tenants.plan，没有订阅到期时间，权益长期有效（方案 §3.10）。 */
export function isLegacyTier(tier: string): boolean {
  return tier === "legacy_pro" || tier === "legacy_invite";
}

/**
 * 会员是否生效中（会员卡「生效中」、徽标显示与套餐比较共用同一口径）：
 * 非 Free 且有效期未过；历史档没有订阅到期时间，来自 tenants.plan，长期有效。
 */
export function membershipActive(
  status: MembershipStatus | null | undefined,
  nowSec = Date.now() / 1000,
): boolean {
  if (!status || status.tier === "free" || status.suspended === true) return false;
  if (isLegacyTier(status.tier)) return true;
  return status.current_period_end != null && status.current_period_end > nowSec;
}

export interface MembershipBadge {
  /** data-tier 取值：档位标识，或 "suspended" */
  tier: string;
  /** 胶囊里显示的短名：Starter / Plus / Pro / Max / 邀请版 / 已暂停 */
  label: string;
  /** 胶囊与窄窗角标里的图标；null 表示无图标（Starter / 历史档 / 已暂停） */
  icon: BadgeIcon | null;
  /** 会员卡 36px 方块的图标 */
  emblem: BadgeIcon;
  /** title / aria-label：含中文副名、到期日，到期 ≤7 天补「还剩 N 天」 */
  title: string;
}

/**
 * 顶栏云端入口的会员等级徽标（设计稿 cloud-badge 的单一真相）。
 * 判定与会员卡 active 同口径：tier !== "free" 且 current_period_end > now；
 * 历史档来自 tenants.plan、没有到期时间（current_period_end 为 null），权益长期有效，照常显示灰色徽标；
 * suspended 优先于档位：被暂停时显示警示色「已暂停」；未登录 / Free / 已到期 / 旧服务端返回 null。
 */
export function membershipBadge(
  status: MembershipStatus | null | undefined,
  nowSec = Date.now() / 1000,
): MembershipBadge | null {
  if (!status) return null;
  if (status.suspended === true) {
    const prev = status.suspended_tier && TIER_ART[status.suspended_tier]
      ? `${tierName(status.suspended_tier)}（${tierSub(status.suspended_tier)}）`
      : "";
    const title = [
      `会员已暂停${prev ? `：${prev}` : ""}`,
      status.suspended_until
        ? `剩余有效期保留至 ${fmtDate(status.suspended_until)}，恢复后继续生效`
        : "恢复后继续生效",
    ].join("，");
    return { tier: "suspended", label: "已暂停", icon: null, emblem: "alert", title };
  }
  if (status.tier === "free") return null;
  const art = tierArt(status.tier);
  if (isLegacyTier(status.tier)) {
    return {
      tier: status.tier,
      label: art.label,
      icon: art.icon,
      emblem: art.emblem,
      title: `会员方案：${tierName(status.tier)}（${tierSub(status.tier)}），历史权益长期有效`,
    };
  }
  if (!status.current_period_end || status.current_period_end <= nowSec) return null;
  const left = daysLeft(status.current_period_end, nowSec);
  return {
    tier: status.tier,
    label: art.label,
    icon: art.icon,
    emblem: art.emblem,
    title: `会员方案：${tierName(status.tier)}（${tierSub(status.tier)}），有效期至 ${fmtDate(status.current_period_end)}${left <= 7 ? `，还剩 ${left} 天` : ""}`,
  };
}

export interface PeriodOption {
  months: number;
  label: string;
  short: string;
  discount: string | null;
}

export const PERIODS: PeriodOption[] = [
  { months: 1, label: "月付", short: "1 个月", discount: null },
  { months: 3, label: "季付", short: "3 个月", discount: "9.5 折" },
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

/** 某套餐指定周期的应付金额（分）：符合首购时取首购价，否则牌价；未配置该周期返回 null。 */
export function periodPriceCents(
  plan: MembershipPlan | undefined,
  months: number,
  firstOk: boolean,
): number | null {
  const p = plan?.periods.find((x) => x.months === months);
  if (!p) return null;
  return (firstOk ? p.first_price_cents : null) ?? p.price_cents;
}

/** 价格展示口径：应付金额、同周期常规牌价（划线原价）与首购促销信息。 */
export interface PriceTag {
  /** 本单应付（分）：符合首购时取首购价，否则常规价 */
  amount: number;
  /** 同周期常规牌价（分），即划线原价 */
  regular: number;
  /** 首购特价：首购价严格低于常规价 */
  promo: boolean;
  /** 相比常规牌价省下的金额（分）；非促销为 0 */
  saving: number;
  /** 折扣文案（如「6.5 折」）；非促销或四舍五入到 10 折时为 null */
  discountLabel: string | null;
}

/**
 * 某套餐指定周期的展示价格：首购资格可用且配置了更低的首购价时标促销，
 * 否则按常规牌价。金额口径与 periodPriceCents 一致，不改变实际下单金额。
 */
export function priceTag(
  plan: MembershipPlan | undefined,
  months: number,
  firstOk: boolean,
): PriceTag | null {
  const p = plan?.periods.find((x) => x.months === months);
  if (!p) return null;
  const regular = p.price_cents;
  const amount = (firstOk ? p.first_price_cents : null) ?? regular;
  const promo = firstOk && p.first_price_cents != null && p.first_price_cents < regular;
  return {
    amount,
    regular,
    promo,
    saving: promo ? regular - amount : 0,
    discountLabel: promo ? discountLabel(amount, regular) : null,
  };
}

/** 折数文案：按十分之几折四舍五入保留一位小数；无折扣或约等于 10 折时返回 null。 */
export function discountLabel(amountCents: number, regularCents: number): string | null {
  if (amountCents <= 0 || regularCents <= 0 || amountCents >= regularCents) return null;
  const tenths = Math.round((amountCents / regularCents) * 100) / 10;
  if (tenths >= 10) return null;
  return `${Number.isInteger(tenths) ? tenths : tenths.toFixed(1)} 折`;
}

/** 多周期相比按月付牌价省下的金额（分）；月付、未配置该周期或没有优惠时为 0。 */
export function savingVsMonthly(plan: MembershipPlan, months: number): number {
  if (months <= 1 || plan.monthly_price_cents <= 0) return 0;
  const p = plan.periods.find((x) => x.months === months);
  if (!p || p.price_cents <= 0) return 0;
  return Math.max(0, plan.monthly_price_cents * months - p.price_cents);
}

/** 档位的云端 AI 每日次数；旧服务端缺字段或为 0 时返回 null，表示不展示。 */
export function aiQuota(plan: MembershipPlan | undefined): number | null {
  const n = plan?.ai_daily_limit ?? 0;
  return n > 0 ? n : null;
}

/**
 * 套餐卡上的「比当前」差异文案：按云端任务 / 云端账号 / 每日执行 / 云端 AI 次数对比当前档位。
 * 各项都不低于当前时写「多」，都不高于时写「少」，互有增减时用带正负号的逐项对比。
 */
export function planDelta(plan: MembershipPlan, current: MembershipPlan | undefined): string {
  if (!current || plan.tier === current.tier) return "";
  const tasks = plan.max_tasks - current.max_tasks;
  const accounts = plan.max_accounts - current.max_accounts;
  const runs = plan.daily_runs - current.daily_runs;
  // 旧云端缺字段时两档都为 0，不比较 AI；只有两端都有正数才纳入差值
  const planAi = plan.ai_daily_limit ?? 0;
  const currentAi = current.ai_daily_limit ?? 0;
  const ai = planAi > 0 && currentAi > 0 ? planAi - currentAi : 0;
  if (tasks === 0 && accounts === 0 && runs === 0 && ai === 0) return "";
  const parts = [
    tasks !== 0 ? `${Math.abs(tasks)} 个任务` : null,
    accounts !== 0 ? `${Math.abs(accounts)} 个账号` : null,
    runs !== 0 ? `每日 ${Math.abs(runs)} 次` : null,
    ai !== 0 ? `AI ${Math.abs(ai)} 次/日` : null,
  ].filter(Boolean) as string[];
  if (tasks >= 0 && accounts >= 0 && runs >= 0 && ai >= 0) return `比当前多 ${parts.join("、")}`;
  if (tasks <= 0 && accounts <= 0 && runs <= 0 && ai <= 0) return `比当前少 ${parts.join("、")}`;
  const signed = [
    tasks !== 0 ? `任务 ${tasks > 0 ? "+" : ""}${tasks}` : null,
    accounts !== 0 ? `账号 ${accounts > 0 ? "+" : ""}${accounts}` : null,
    runs !== 0 ? `每日 ${runs > 0 ? "+" : ""}${runs}` : null,
    ai !== 0 ? `AI ${ai > 0 ? "+" : ""}${ai} 次/日` : null,
  ].filter(Boolean) as string[];
  return `比当前 ${signed.join("、")}`;
}

export interface ExpiryReminder {
  /** 去重键：同一账号同一到期时间只提醒一次 */
  stamp: string;
  title: string;
  body: string;
}

/**
 * 会员到期前 3 天起的系统通知内容（在售付费档、未暂停、距到期 ≤3 天）。
 * Free / 历史档（长期有效）/ 已暂停 / 已过期 / 旧服务端返回 null。
 */
export function expiryReminder(
  status: MembershipStatus | null | undefined,
  nowSec = Date.now() / 1000,
): ExpiryReminder | null {
  if (!status || !membershipActive(status, nowSec)) return null;
  if (isLegacyTier(status.tier) || !status.current_period_end) return null;
  const left = daysLeft(status.current_period_end, nowSec);
  if (left > 3) return null;
  const name = `${tierName(status.tier)}（${tierSub(status.tier)}）`;
  const when = left === 0 ? "今天到期" : `还剩 ${left} 天到期`;
  return {
    stamp: `${status.tier}|${status.current_period_end}`,
    title: `TimerBox · ${tierName(status.tier)} 会员${left === 0 ? "今天到期" : `还剩 ${left} 天到期`}`,
    body: `你的 ${name}会员${when}（${fmtDate(status.current_period_end)}）。到期后按 Free 执行，不自动扣款；打开 TimerBox 到「云端 → 会员中心」即可续费。`,
  };
}

/** 六位以内可读的“剩余 mm:ss”。 */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return `${String(Math.floor(s / 60)).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
}

export interface UsageAlerts {
  /** 已达上限的项（含恢复 / 处理说明） */
  full: string[];
  /** 已达到 80% 的项（温和提示） */
  near: string[];
}

/**
 * 额度用量的已达上限 / 接近上限提示文案：会员中心用量卡与云端中心摘要卡共用同一口径，
 * 避免两处各写一套文案后口径漂移。
 */
export function usageAlerts(status: MembershipStatus): UsageAlerts {
  const ent = status.entitlements;
  const u = status.usage;
  const rows = [
    { label: "云端任务", used: u.cloud_tasks, limit: ent.cloud_tasks },
    { label: "云端账号（按凭据条数）", used: u.cloud_accounts, limit: ent.cloud_accounts },
    { label: "绑定设备", used: u.devices, limit: ent.devices },
    { label: "今日执行", used: u.daily_cloud_runs.used, limit: ent.daily_cloud_runs },
  ];
  const tzText = u.daily_cloud_runs.timezone === "Asia/Shanghai" ? "北京时间" : u.daily_cloud_runs.timezone;
  const resetText = fmtDateTime(u.daily_cloud_runs.reset_at);
  const full = rows.filter((r) => r.limit > 0 && r.used >= r.limit);
  const near = rows.filter((r) => r.limit > 0 && r.used < r.limit && r.used / r.limit >= 0.8);
  const fullText = full.map((r) => {
    if (r.label === "今日执行") {
      return `今日执行额度已用完，${tzText} ${resetText} 重置，重置前不再新建云端作业（已排队的不受影响）`;
    }
    if (r.label === "云端任务") {
      return `云端任务已达上限（${r.used}/${r.limit}），新任务无法改由云端执行；可切回本地或删除不用的任务，或升级会员`;
    }
    if (r.label === "绑定设备") {
      return `绑定设备已达上限（${r.used}/${r.limit}），新设备无法连接；可移除不用的设备，或升级会员`;
    }
    return `云端账号已达上限（${r.used}/${r.limit}），新凭据无法上传；可删除不用的账号，或升级会员`;
  });
  const nearText = near.map((r) => {
    if (r.label === "今日执行") {
      return `今日执行额度已用 80% 以上，${tzText}次日 00:00 重置；超出后今日不再新建云端作业，已排队的不受影响。`;
    }
    return `${r.label.replace(/（.*）/, "")}已用 80% 以上（${r.used}/${r.limit}），接近上限。`;
  });
  return { full: fullText, near: nearText };
}
