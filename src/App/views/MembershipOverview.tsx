import { trialLabel } from "./TrialPanel";
import type { ReactNode } from "react";
import {
  ChevronRight,
  Cloud,
  Leaf,
  Crown,
  Gem,
  Sparkles,
  Medal,
  CalendarDays,
  Layers,
  Users,
  Monitor,
  Zap,
  History,
  Webhook,
  Copy,
  Bot,
  Flame,
  CheckCircle2,
  Info,
} from "lucide-react";
import type { MembershipStatus, MembershipPlan } from "../../api";
import {
  tierRank,
  tierName,
  tierSub,
  isLegacyTier,
  firstEligible,
  membershipSource,
  fmtDate,
  fmtDateTime,
  daysLeft,
  usageAlerts,
} from "./membershipModel";
import yue from "../../assets/pet/body-base.png";
export const emblem = (tier: string) => [Cloud, Leaf, Crown, Gem, Sparkles][tierRank(tier)] ?? Medal;
export function Panorama() {
  return (
    <div className="ma-art" aria-hidden="true">
      <svg viewBox="0 0 760 200" preserveAspectRatio="xMaxYMid slice">
        <defs>
          <linearGradient id="ridge" x2="0" y2="1">
            <stop stopColor="var(--mount)" />
            <stop offset="1" stopColor="var(--mist)" />
          </linearGradient>
          <radialGradient id="halo">
            <stop stopColor="#fffbe0" stopOpacity=".96" />
            <stop offset="1" stopColor="#ffe9b6" stopOpacity="0" />
          </radialGradient>
        </defs>
        <circle fill="url(#halo)" cx="564" cy="102" r="141" />
        <g fill="none" stroke="var(--gold)" strokeWidth=".8" transform="translate(578 111)">
          {[77, 94, 99, 131].map((r) => (
            <circle r={r} key={r} opacity={r > 100 ? 0.4 : 0.8} />
          ))}
          {Array.from({ length: 60 }, (_, i) => (
            <path
              key={i}
              transform={"rotate(" + i * 6 + ")"}
              d={i % 5 ? "M0 -93v4" : "M0 -93v11"}
              strokeWidth={i % 5 ? 0.9 : 1.7}
            />
          ))}
          <ellipse rx="207" ry="62" transform="rotate(-18)" />
          <ellipse rx="207" ry="62" transform="rotate(-15)" opacity=".4" />
        </g>
        <circle cx="578" cy="111" r="75" fill="#fff9da" opacity=".5" />
        <g className="ma-hands" stroke="var(--gold)" strokeLinecap="round" strokeWidth="4">
          <path d="M547 92L578 111L624 84" fill="none" />
          <circle cx="578" cy="111" r="4" fill="var(--mist)" />
        </g>
        <path
          fill="url(#ridge)"
          opacity=".55"
          d="M190 204L340 157 388 155 450 116 468 123 497 107 531 135 628 108 678 132 751 84 790 109V205Z"
        />
        <path
          fill="url(#ridge)"
          d="M219 201L337 173 381 168 428 145 475 159 497 147 564 180 671 128 699 137 736 110 770 95V205Z"
        />
        <path fill="var(--mount)" opacity=".65" d="M261 201Q352 153 489 176T701 159L770 127V202Z" />
        {Array.from({ length: 18 }, (_, i) => (
          <path
            key={i}
            transform={"translate(0 " + i * 2.7 + ")"}
            d={"M140 207Q300 " + (144 + i) + " 460 177T773 " + (132 - i * 1.6)}
            fill="none"
            stroke="var(--shine)"
            strokeWidth=".8"
            opacity={1 - i * 0.045}
          />
        ))}
        {[
          [492, 50, 1],
          [718, 69, 0.9],
          [412, 113, 0.65],
          [669, 25, 0.55],
          [451, 76, 0.45],
          [534, 113, 0.48],
          [743, 31, 0.4],
          [650, 133, 0.65],
        ].map(([x, y, k]) => (
          <path
            key={x}
            transform={"translate(" + x + " " + y + ")scale(" + k + ")"}
            d="M0 -10Q1 -1 8 0Q1 1 0 10Q-1 1 -8 0Q-1 -1 0 -10"
            fill="var(--gold)"
          />
        ))}
      </svg>
      <img src={yue} alt="" />
    </div>
  );
}
interface OverviewProps {
  status: MembershipStatus;
  tier: string;
  plans: MembershipPlan[];
  expired: boolean;
  select: (tier: string) => void;
  onLogs?: () => void;
  children: ReactNode;
  details: ReactNode;
}
export function MembershipOverview({
  status: s,
  tier: t,
  plans,
  expired,
  select,
  onLogs,
  children,
  details,
}: OverviewProps) {
  const e = s.entitlements,
    u = s.usage,
    a = s.achievements;
  const Icon = emblem(t),
    legacy = isLegacyTier(t),
    free = t === "free",
    end = s.current_period_end;
  const source = membershipSource(s);
  const next = plans.filter((p) => tierRank(p.tier) > tierRank(t)).sort((a, b) => a.sort_order - b.sort_order)[0];
  const preferred = plans.find((p) => p.tier === (expired ? s.subscription_tier : "plus") && p.tier !== "free") ?? next;
  const first = firstEligible(s, 1) && preferred?.periods.some((p) => p.months === 1 && p.first_price_cents != null);
  const full = u.cloud_tasks >= e.cloud_tasks && !!next && !free;
  const badge = s.suspended
    ? "已暂停"
    : legacy
      ? "长期有效"
      : expired
        ? "已过期"
        : free
          ? "基础权益"
          : end && daysLeft(end) <= 7
            ? "即将到期"
            : source === "register"
              ? "注册赠送"
              : source === "compensation"
                ? "补偿到账"
                : "生效中";
  const metrics = a
    ? ([
        [CheckCircle2, "累计成功", a.total_success, "次"],
        [Flame, "连续正常运行", a.streak_days, "天"],
        [Zap, "今日云端完成", a.today_done, "次"],
        [Layers, "托管任务", a.hosted_tasks, "个"],
      ] as const)
    : null;
  const quotas = [
    [Layers, "云端任务", u.cloud_tasks, e.cloud_tasks],
    [Users, "云端账号", u.cloud_accounts, e.cloud_accounts],
    [Monitor, "绑定设备", u.devices, e.devices],
    [Zap, "今日执行", u.daily_cloud_runs.used, e.daily_cloud_runs],
  ] as const;
  // 云端 AI 次数由会员档位决定（Free 30 … Max 800）；旧云端没有该字段时不补「未包含」误导
  const aiDaily = e.ai_daily_limit ?? 0;
  const benefits = [
    [History, "日志留存", e.log_retention_days + " 天"],
    [Webhook, "Webhook", e.webhook ? "已开通" : "未包含"],
    [Copy, "批量创建", e.batch_create ? "已开通" : "未包含"],
    ...(aiDaily > 0 ? ([[Bot, "云端 AI 次数", aiDaily + " 次/日"]] as const) : []),
  ] as const;
  const runs = u.daily_cloud_runs;
  const { full: limits, near } = usageAlerts(s);
  return (
    <section className="ma-page" aria-label="当前会员">
      <div
        className="ma-hero"
        data-tier={t}
        onPointerMove={(ev) => {
          const el = ev.currentTarget;
          el.style.setProperty("--light", ev.clientX - el.getBoundingClientRect().left + "px");
        }}
      >
        <Panorama />
        <div className="ma-identity">
          <span className="ma-seal" data-tier={t}>
            <Icon />
          </span>
          <div>
            <div className="ma-brand">TIMERBOX MEMBER</div>
            <div className="ma-name">
              {tierName(t)} <span>{legacy ? "永久会员" : tierSub(t)}</span>
            </div>
          </div>
          <small>{badge}</small>
        </div>
        <div className="ma-valid">
          <CalendarDays />
          {legacy
            ? "历史会员权益长期有效"
            : free
              ? s.trial ? "本地永久免费 · " + trialLabel(s.trial) : "本地功能始终免费 · 云端按免费版额度执行"
              : end
                ? fmtDate(end) + " 到期 · 剩余 " + daysLeft(end) + " 天 · 不自动扣款"
                : null}
        </div>
        <div className="ma-line">
          <button
            className="ma-main"
            onClick={() => select(legacy ? t : free ? (preferred?.tier ?? t) : full ? next.tier : t)}
          >
            {legacy || s.suspended || !s.membership_enabled
              ? "查看权益"
              : expired
                ? "恢复会员"
                : free
                  ? first
                    ? "首购优惠"
                    : "开通会员"
                  : full
                    ? "扩充额度"
                    : "续费会员"}
            <ChevronRight />
          </button>
          {!legacy && !free && next && !full && (
            <button className="ma-soft" onClick={() => select(next.tier)}>升级套餐<ChevronRight /></button>
          )}
        </div>
      </div>
      {children}
      {metrics && (
        <section aria-label="累计成果">
          <div className="ma-title">
            <h2>云端成果</h2>
            {onLogs && (
              <button onClick={onLogs}>
                执行日志
                <ChevronRight />
              </button>
            )}
          </div>
          <div className="ma-box ma-four ma-stats">
            {metrics.map(([I, label, n, unit]) => (
              <div key={label}>
                <span>
                  <I />
                  {label}
                </span>
                <b>{n.toLocaleString("en-US")}</b> {unit}
              </div>
            ))}
          </div>
        </section>
      )}
      <section aria-label="额度用量">
        <div className="ma-title ma-quota">
          <h2>额度用量</h2>{" "}
          {limits.length > 0 && (
            <details className="ma-rules ma-limits membership-usage-warn is-full">
              <summary>已达上限 · 查看影响</summary>
              {limits.join("；")}。
              {!legacy && next && (
                <button className="secondary-link" onClick={() => select(next.tier)}>
                  升级会员
                </button>
              )}
            </details>
          )}
          <span title={runs.timezone}>执行次数下次重置 {fmtDateTime(runs.reset_at)}</span>
        </div>
        <div className="ma-box ma-four ma-usage">
          {quotas.map(([I, label, n, max]) => (
            <div
              key={label}
              className={n >= max ? "ma-full" : ""}
              title={label === "云端账号" ? "每条凭据占用一个账号名额" : undefined}
            >
              <span>
                <I />
                {label}
              </span>
              <b>{n}</b> / {max}
              <i aria-hidden="true">
                <em style={{ width: (max > 0 ? Math.min(100, (n / max) * 100) : 0) + "%" }} />
              </i>
              {n > max ? "超出 " + (n - max) : n === max ? "已满" : "剩余 " + (max - n)}
            </div>
          ))}
        </div>
        {near.length > 0 && (
          <p className="membership-usage-warn">
            <Info />
            {near.join(" ")}
          </p>
        )}
      </section>
      <div className="ma-title">
        <h2>我的权益</h2>
        <button onClick={() => select(t)}>
          全部权益
          <ChevronRight />
        </button>
      </div>
      <div className="ma-four ma-perks">
        {benefits.map(([I, label, v]) => (
          <div key={label}>
            <I />
            <div>
              <strong>{label}</strong>
              {v}
            </div>
          </div>
        ))}
      </div>
      {details}
    </section>
  );
}
