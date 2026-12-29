import { useEffect, useRef, useState } from "react";
import { CircleAlert, Info, Ticket } from "lucide-react";
import { api, type MembershipDowngrade, type MembershipPlan, type MembershipStatus } from "../../api";
import {
  daysLeft,
  firstEligible,
  fmtDate,
  fmtDateTime,
  isLegacyTier,
  membershipActive,
  membershipBadge,
  periodPriceCents,
  tierArt,
  tierName,
  tierSub,
  yuan,
  type MembershipOpenTarget,
} from "./membershipModel";
import { TierEmblem } from "./TierBadge";
import "./membership.css";

interface Props {
  status: MembershipStatus;
  /** 未读站内通知条数（来自 dashboard.unread_notices） */
  unread?: number;
  /** 递增信号：顶栏点「云端」进来时聚焦会员摘要卡（与会员页内会员卡分工） */
  focusSignal?: number;
  /** 打开会员中心并落在指定位置 */
  onViewTasks?: () => void;
  onViewDevices?: () => void;
  onOpen: (target: MembershipOpenTarget) => void;
}

function summaryLine(tasks: number, accounts: number, runs: number): string {
  return `${tasks} 个云端任务 / ${accounts} 个云端账号 / 每日 ${runs} 次`;
}

/** 用量达到 80% 起标黄提醒（与会员中心额度用量的提醒口径一致） */
function nearLimit(used: number, limit: number): boolean {
  return limit > 0 && used / limit >= 0.8;
}

/**
 * 云端中心概览里的只读会员摘要卡：档位、到期、占用指标与入口链接。
 * 会员操作（套餐比较、订单、推荐、通知、保留项、兑换、支付）统一收进会员中心，
 * 避免云端中心与会员页两套会员页面并行。
 */
export default function MembershipSummary({ status, unread = 0, focusSignal = 0, onViewTasks, onViewDevices, onOpen }: Props) {
  const cardRef = useRef<HTMLElement>(null);
  const handledFocus = useRef(0);
  const alive = useRef(true);
  const [downgrade, setDowngrade] = useState<MembershipDowngrade | null>(null);
  /** 到期提醒条的一键续费要用当前档月付价：只在到期前 7 天内拉一次套餐表 */
  const [plans, setPlans] = useState<MembershipPlan[]>([]);

  const active = membershipActive(status);
  const effTier = active ? status.tier : "free";
  const legacy = isLegacyTier(status.tier);
  const badge = membershipBadge(status) ?? {
    tier: effTier,
    label: "",
    icon: null,
    emblem: tierArt(effTier).emblem,
    title: "",
  };
  const ent = status.entitlements;
  const usage = status.usage;
  const left = active && status.current_period_end ? daysLeft(status.current_period_end) : null;
  const expiring = active && left !== null && left <= 7;
  const expiredWithoutSub =
    !active && status.current_period_end != null && status.current_period_end <= Date.now() / 1000;
  const expired = !active && !legacy && (expiredWithoutSub || downgrade?.expired_at != null);
  const suspended = status.suspended === true;
  const suspendNote = (status.suspended_note ?? "").trim();
  const suspendNoteShown = suspendNote.length > 120 ? `${suspendNote.slice(0, 120)}…` : suspendNote;
  const renewPlan = expiring && status.membership_enabled ? plans.find((p) => p.tier === effTier) : undefined;
  const periodEnd = status.current_period_end;
  const renewCents = renewPlan ? periodPriceCents(renewPlan, 1, firstEligible(status, 1)) : null;


  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  // 到期前 7 天与已到期时补读一次降级状态：摘要卡要显示受影响的任务 / 账号数、
  // 「配置与凭据保留至哪天」以及是否已超出 Free 上限
  useEffect(() => {
    if (!expiredWithoutSub && !expiring) {
      setDowngrade(null);
      return;
    }
    let aliveLocal = true;
    api
      .getMembershipDowngrade()
      .then((state) => {
        if (aliveLocal && alive.current) setDowngrade(state);
      })
      .catch(() => {
        if (aliveLocal && alive.current) setDowngrade(null);
      });
    return () => {
      aliveLocal = false;
    };
  }, [expiredWithoutSub, expiring, status.tier, status.current_period_end]);

  // 到期提醒条的一键续费：按当前档月付价展示金额，所以到期前 7 天内拉一次套餐表
  useEffect(() => {
    if (!expiring) {
      setPlans([]);
      return;
    }
    let aliveLocal = true;
    api
      .getMembershipPlans()
      .then((list) => {
        if (aliveLocal && alive.current) setPlans(list);
      })
      .catch(() => {
        if (aliveLocal && alive.current) setPlans([]);
      });
    return () => {
      aliveLocal = false;
    };
  }, [expiring]);

  // 顶栏点「云端」：滚到摘要卡并聚焦（每次信号只处理一次）
  useEffect(() => {
    if (!focusSignal || handledFocus.current === focusSignal) return;
    const card = cardRef.current;
    if (!card) return;
    handledFocus.current = focusSignal;
    card.focus?.({ preventScroll: true });
  }, [focusSignal]);

  const canChooseTasks = !!downgrade && downgrade.limit_tasks > 0 && (downgrade.over_limit || downgrade.paused_now > 0);
  const limits = [
    ["云端任务", usage.cloud_tasks, ent.cloud_tasks],
    ["云端账号", usage.cloud_accounts, ent.cloud_accounts],
    ["绑定设备", usage.devices, ent.devices],
    ["今日执行", usage.daily_cloud_runs.used, ent.daily_cloud_runs],
  ] as const;
  const full = limits.filter(([, used, max]) => max > 0 && used >= max);
  const near = limits.filter(([, used, max]) => used < max && nearLimit(used, max));
  const expiryWillPause = downgrade?.expiry_will_pause ?? 0;
  const expiryAffectedAccounts = downgrade?.expiry_affected_accounts ?? 0;
  const expiryAccounts = downgrade?.expiry_accounts ?? usage.cloud_accounts;
  const expiryTierLabel = downgrade?.expiry_tier_name ?? "Free（免费版）";
  const expiryLine =
    downgrade?.expiry_limit_tasks != null
      ? summaryLine(downgrade.expiry_limit_tasks, downgrade.expiry_limit_accounts ?? 3, downgrade.expiry_limit_runs ?? 30)
      : summaryLine(1, 3, 30);

  return (
    <section ref={cardRef} className="membership-card membership-summary panel" aria-label="会员摘要" tabIndex={-1}>
      <div className="membership-card-main">
        <div className="membership-tier">
          <TierEmblem badge={badge} />
          <div>
            <div className="membership-tier-line">
              <strong>{tierName(effTier)}</strong>
              <span>{tierSub(effTier)}</span>
              {suspended ? (
                <span className="secondary-badge warn">已暂停</span>
              ) : active ? (
                <span className="secondary-badge ok">生效中</span>
              ) : null}
            </div>
            {active && <p>{status.current_period_end
              ? "到期时间 " + fmtDate(status.current_period_end) + (left !== null ? " · 还剩 " + left + " 天" : "") + " · 到期不自动扣款"
              : "历史权益长期有效 · 不自动扣款"}</p>}
          </div>
        </div>
        <button className="btn btn-ghost btn-sm" onClick={() => onOpen("overview")}>会员中心 ↗</button>
      </div>
      {suspended && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>
            会员权益已被管理员暂停
            {suspendNoteShown ? <span title={suspendNote}>：{suspendNoteShown}</span> : null}。
            {status.suspended_until ? `剩余有效期保留至 ${fmtDate(status.suspended_until)}，恢复后继续生效；` : ""}
            {status.trial ? "暂停期间云端托管按当前权益核定" : "暂停期间按 Free 档位执行"}，如有疑问请联系管理员。
          </span>
        </div>
      )}
      {expiring && periodEnd && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>
            {left === 0 ? "会员今天到期" : `会员 ${left} 天后到期`}（{fmtDate(periodEnd)}）。到期后回落到 {expiryTierLabel}：{expiryLine}；
            {expiryWillPause > 0 && downgrade?.expiry_limit_tasks === 0
              ? `这 ${expiryWillPause} 个云端任务到期后都会暂停，可切回本地继续执行`
              : expiryWillPause > 0
              ? `你当前 ${downgrade?.cloud_tasks ?? usage.cloud_tasks} 个云端任务，将有 ${expiryWillPause} 个超出上限、到期后暂停（由你选择保留项，不静默删除）`
              : "当前云端任务在额度内，到期不受影响"}
            {expiryAffectedAccounts > 0
              ? `；${expiryAccounts} 个云端账号中有 ${expiryAffectedAccounts} 个超出上限（不会删除，但到期后不能再新增）`
              : ""}。
          </span>
          <div className="membership-expiring-actions">
            {renewCents != null && (
              <button className="btn btn-primary btn-sm" type="button" onClick={() => onOpen({ tier: effTier, cents: renewCents, periodEnd })}>
                {`续费 1 个月 ${yuan(renewCents)}`}
              </button>
            )}
            {canChooseTasks && downgrade?.expiry_limit_tasks !== 0 && (
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => onOpen("overview")}>
                选择保留任务
              </button>
            )}
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => onOpen("plans")}>
              比较其他套餐
            </button>
          </div>
        </div>
      )}
      {expired && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>
            {downgrade?.keep_until != null && downgrade.within_keep_window !== false
              ? `会员已到期。配置与凭据保留至 ${fmtDateTime(downgrade.keep_until)}（还剩 ${daysLeft(downgrade.keep_until)} 天），续费即可恢复。`
              : downgrade?.keep_until != null && downgrade.within_keep_window === false
                ? `会员已到期超过 30 天（保留期已于 ${fmtDateTime(downgrade.keep_until)} 结束）。超出 Free 上限的配置不再保留，续费后需重新启用。`
                : "会员已到期。配置与凭据保留 30 天，续费即可恢复。"}
          </span>
          <div className="membership-expiring-actions">
            {canChooseTasks && (
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => onOpen("overview")}>
                选择保留任务
              </button>
            )}
            <button className="btn btn-primary btn-sm" type="button" onClick={() => onOpen("plans")}>
              选择套餐续费
            </button>
          </div>
        </div>
      )}
      {legacy && (
        <p className="membership-summary-note">
          {tierName(status.tier)}（{tierSub(status.tier)}）来自早期方案，权益长期有效、无需续费；可点「查看套餐对比」了解各档差异。
        </p>
      )}
      {full.length > 0 && (
        <p className="membership-usage-warn is-full" role="status">
          <Info size={14} aria-hidden="true" />
          <span>
            {full.map(([label, used, max]) => label + " " + used + "/" + max).join("、")} 已达上限
            <button className="secondary-link" type="button" onClick={() => onOpen("overview")}>
              查看额度详情
            </button>
          </span>
        </p>
      )}
      {near.length > 0 && (
        <p className="membership-usage-warn" role="status">
          <Info size={14} aria-hidden="true" />
          <span>{near.map(([label]) => label).join("、")}额度已用 80% 以上</span>
        </p>
      )}
      <details className="membership-details">
        <summary>额度与快捷操作</summary>
        <div className="workspace-limits membership-metrics">
          <Metric label="云端任务" used={usage.cloud_tasks} limit={ent.cloud_tasks} onClick={onViewTasks ?? (() => onOpen("overview"))} />
          <Metric label="云端账号" used={usage.cloud_accounts} limit={ent.cloud_accounts} onClick={() => onOpen("overview")} />
          <Metric label="绑定设备" used={usage.devices} limit={ent.devices} onClick={onViewDevices ?? (() => onOpen("overview"))} />
          <Metric label="今日执行" used={usage.daily_cloud_runs.used} limit={ent.daily_cloud_runs} onClick={() => onOpen("overview")} />
        </div>
        <p className="membership-summary-note">本地功能始终免费，不受会员影响。</p>
        <div className="membership-card-foot">
          <div className="membership-card-links membership-card-actions">
            <button
              className={"btn btn-sm " + (legacy ? "btn-ghost" : "btn-primary")}
              type="button"
              onClick={() => onOpen("plans")}
            >
              {legacy ? "查看套餐对比" : active ? "续费 / 升级" : "升级会员"}
            </button>
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => onOpen("redeem")}>
              <Ticket size={14} aria-hidden="true" />兑换会员码
            </button>

            <button className="secondary-link" type="button" onClick={() => onOpen("orders")}>订单记录</button>
            <button className="secondary-link" type="button" onClick={() => onOpen("referral")}>推荐有礼</button>
            <button className="secondary-link" type="button" onClick={() => onOpen("notices")}>
              通知记录{unread > 0 ? `（${unread} 未读）` : ""}
            </button>
            <button className="secondary-link" type="button" onClick={() => onOpen("overview")}>会员详情</button>
          </div>
        </div>
      </details>
    </section>
  );
}

function Metric({ label, used, limit, onClick }: { label: string; used: number; limit: number; onClick: () => void }) {
  const percent = limit > 0 ? Math.min(100, used / limit * 100) : 0;
  return <button className="membership-metric" onClick={onClick}>
    <small>{label}</small>
    <span><b className={nearLimit(used, limit) ? "is-warn" : undefined}>{used}</b> / {limit}</span>
    <i><em style={{ width: percent + "%" }} /></i>
  </button>;
}
