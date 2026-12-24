import { useState } from "react";
import { Bot, Check, ChevronRight, Info } from "lucide-react";
import type { MembershipPlan, MembershipStatus } from "../../api";
import {
  tierRank,
  tierName,
  isLegacyTier,
  PERIODS,
  periodOf,
  priceTag,
  aiQuota,
  firstEligible,
  planDelta,
  yuan,
  savingVsMonthly,
} from "./membershipModel";
import { emblem } from "./MembershipOverview";

interface Props {
  plans: MembershipPlan[];
  status: MembershipStatus;
  currentTier: string;
  initialTier?: string;
  busyKey: string;
  onBuy: (plan: MembershipPlan, months: number) => void;
}
const ALL_ROWS = [
  ["云端任务", "max_tasks"],
  ["云端账号", "max_accounts"],
  ["绑定设备", "max_devices"],
  ["每日执行", "daily_runs"],
  ["云端 AI（次/日）", "ai_daily_limit"],
  ["日志留存", "log_retention_days"],
  ["Webhook", "webhook"],
  ["批量创建", "batch_create"],
] as const;
type RowKey = (typeof ALL_ROWS)[number][1];
function cell(q: MembershipPlan, k: RowKey) {
  const value = q[k];
  if (typeof value === "boolean") return value ? <Check aria-label="支持" /> : "—";
  if (k === "ai_daily_limit") return value ? String(value) : "—";
  return value + (k === "log_retention_days" ? " 天" : "");
}
export default function MembershipPlans({ plans, status, currentTier, initialTier, busyKey, onBuy }: Props) {
  const [months, setMonths] = useState(1);
  const [chosen, setChosen] = useState(initialTier ?? (currentTier === "free" ? "plus" : currentTier));
  const [faq, toggleFaq] = useState(false);
  const ordered = plans.filter((p) => !isLegacyTier(p.tier)).sort((a, b) => a.sort_order - b.sort_order);
  // 旧云端没有云端 AI 次数（或会员开关关闭时 Free 为 0 且没有其他档位）：整行不渲染，避免一排「—」
  const rows = ALL_ROWS.filter(([, k]) => k !== "ai_daily_limit" || ordered.some((p) => (p.ai_daily_limit ?? 0) > 0));
  const current = ordered.find((p) => p.tier === currentTier);
  const plan =
    ordered.find((p) => p.tier === chosen) ??
    (currentTier === "free" ? ordered.find((p) => p.tier !== "free") : current) ??
    current ??
    ordered[0];
  if (!plan) return <div className="ma-empty">暂无可用套餐，请稍后刷新。</div>;
  const first = firstEligible(status, months);
  const tagOf = (p: MembershipPlan) => (p.tier === "free" ? null : priceTag(p, months, first));
  const price = (p: MembershipPlan) => (p.tier === "free" ? 0 : tagOf(p)?.amount ?? null);
  const planTag = tagOf(plan);
  const amount = price(plan),
    regular = planTag?.regular ?? null;
  const promo = !!planTag?.promo;
  const discount = planTag?.discountLabel ?? null;
  const saving = promo && planTag ? planTag.saving : savingVsMonthly(plan, months);
  const ai = aiQuota(plan);
  const legacy = isLegacyTier(currentTier);
  const lower = tierRank(plan.tier) < tierRank(currentTier);
  const delta = legacy ? "" : planDelta(plan, current);
  const tail =
    amount != null && months > 1 && plan.tier !== "free"
      ? "约 " + yuan(Math.round(amount / months)) + " / 月"
      : plan === current
        ? "到期不自动扣款"
        : "";
  const summaryBits = [ai != null ? `含云端 AI ${ai} 次/日` : "", delta, tail].filter(Boolean);
  const disabled =
    !status.membership_enabled ||
    status.suspended ||
    legacy ||
    lower ||
    plan.tier === "free" ||
    amount == null ||
    !!busyKey;
  const action = !status.membership_enabled
    ? "暂未开放"
    : status.suspended
      ? "权益已暂停"
      : legacy
        ? "历史权益无需购买"
        : lower
          ? "当前档位更高"
          : plan.tier === "free"
            ? "当前档位"
            : amount == null
              ? "暂不支持该周期"
              : busyKey.startsWith("buy-")
                ? "下单中…"
                : plan === current
                  ? "续费此档"
                  : "订阅 " + plan.name;
  return (
    <section className="ma-page" aria-label="套餐比较">
      <div className="ma-title ma-billing">
        <button aria-expanded={faq} onClick={() => toggleFaq(!faq)}>
          <strong>选择套餐</strong>
          <Info aria-label="购买说明" />
        </button>
        <div className="ma-switch" role="group" aria-label="付费周期">
          {PERIODS.map((o) => (
            <button key={o.months} aria-pressed={months === o.months} onClick={() => setMonths(o.months)}>
              {o.label}
              {o.discount && <small> · {o.discount}</small>}
            </button>
          ))}
        </div>
      </div>
      {faq && (
        <div className="ma-rules">
          首购价仅首单月付，退款不恢复首购资格。续费从当前有效期末顺延，不自动扣款。到期后超额任务会暂停，配置与凭据保留
          30 天。请按支付宝订单显示的唯一金额付款，超时请勿重复支付。购买后 7 天内未产生云端执行可申请人工退款。
        </div>
      )}
      {legacy && (
        <p className="membership-legacy-note">
          当前是 {tierName(currentTier)}，权益长期有效，无需续费也不能回退；以下各档仅供对比。
        </p>
      )}
      <div
        className="ma-levels"
        style={{ gridTemplateColumns: "repeat(" + ordered.length + ",minmax(0,1fr))" }}
        role="group"
        aria-label="选择对比档位"
      >
        {ordered.map((q) => {
          const I = emblem(q.tier),
            cents = price(q),
            tag = tagOf(q),
            ai = aiQuota(q);
          return (
            <button
              data-tier={q.tier}
              key={q.tier}
              aria-pressed={q === plan}
              aria-current={q === current}
              onClick={() => setChosen(q.tier)}
            >
              <span>
                <I />
                {q.name}
              </span>
              {q.subtitle}
              {q === current ? " · 当前" : ""}
              <span className="ma-price">
                <b>{cents === null ? "—" : yuan(cents)}</b>
                {tag?.promo && (
                  <del aria-label={`原价 ${yuan(tag.regular)}`}>原价 {yuan(tag.regular)}</del>
                )}
              </span>
              {ai != null && (
                <small className="ma-ai" title={`云端 AI 每日 ${ai} 次请求`}>
                  <Bot aria-hidden="true" />
                  AI {ai} 次/日
                </small>
              )}
            </button>
          );
        })}
      </div>
      <div className="ma-summary">
        <div aria-live="polite">
          <strong>
            {plan.subtitle} ·{" "}
            {plan.tier === "free"
              ? "免费使用"
              : periodOf(months).short + " " + (amount === null ? "暂不可用" : yuan(amount))}
            {promo && regular != null && (
              <>
                {" "}
                <del aria-label={`原价 ${yuan(regular)}`}>原价 {yuan(regular)}</del>
              </>
            )}
          </strong>
          {saving > 0 && (
            <small>
              {promo ? "首购特价 · 省 " : "比月付省 "}
              {yuan(saving)}
              {promo && discount ? ` · ${discount}` : ""}
            </small>
          )}
          <span>{summaryBits.join(" · ")}</span>
        </div>
        <button className="ma-main" disabled={disabled} onClick={() => onBuy(plan, months)}>
          {action}
          {!disabled && <ChevronRight />}
        </button>
      </div>
      <table className="ma-box ma-compare">
        <thead>
          <tr>
            <th>权益对比</th>
            {ordered.map((q) => (
              <th key={q.tier} data-pick={q === plan}>
                {q.name}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map(([label, k]) => (
            <tr key={k}>
              <td>{label}</td>
              {ordered.map((q) => (
                <td key={q.tier} data-pick={q === plan}>
                  {cell(q, k)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
