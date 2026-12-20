import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  BadgeCheck,
  Bell,
  Check,
  CircleAlert,
  Clock3,
  Copy,
  Crown,
  Info,
  RefreshCw,
  Ticket,
  X,
} from "lucide-react";
import { api, type BillingOrder, type MembershipNotice, type MembershipPlan, type MembershipStatus, type RedeemPreview } from "../../api";
import BaseDialog from "../../BaseDialog";
import {
  clock,
  daysLeft,
  durationLabel,
  firstEligible,
  fmtDate,
  fmtDateTime,
  membershipSource,
  monthsLabel,
  orderPending,
  orderStatusLabel,
  periodOf,
  PERIODS,
  planBlurb,
  projectedEnd,
  sourceLabel,
  tierName,
  tierRank,
  tierSub,
  yuan,
} from "./membershipModel";
import "./secondary.css";
import "./membership.css";

interface Props {
  accountEmail: string;
  /** 账号变化或操作完成后刷新云端中心（顶部账号条、未读角标） */
  onChanged?: () => void | Promise<void>;
  notify: (text: string) => void;
}

type Tab = "overview" | "plans" | "orders";
type Dialog = null | { kind: "pay"; order: BillingOrder } | { kind: "redeem" } | { kind: "notices" };

function idemKey(): string {
  const buf = new Uint8Array(12);
  crypto.getRandomValues(buf);
  return [...buf].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** 会员中心：通知横幅、会员卡、套餐比较、订单记录、额度用量与支付/兑换/通知弹窗。 */
export default function MembershipPart({ accountEmail, onChanged, notify }: Props) {
  const [plans, setPlans] = useState<MembershipPlan[]>([]);
  const [status, setStatus] = useState<MembershipStatus | null>(null);
  const [orders, setOrders] = useState<BillingOrder[]>([]);
  const [notices, setNotices] = useState<MembershipNotice[]>([]);
  const [unread, setUnread] = useState(0);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [tab, setTab] = useState<Tab>("overview");
  const [dialog, setDialog] = useState<Dialog>(null);
  const [dismissed, setDismissed] = useState(false);
  const [msg, setMsg] = useState("");
  const [busyKey, setBusyKey] = useState("");
  const msgTimer = useRef<number | undefined>(undefined);
  const seq = useRef(0);
  const alive = useRef(true);

  const show = useCallback((text: string) => {
    setMsg(text);
    window.clearTimeout(msgTimer.current);
    msgTimer.current = window.setTimeout(() => setMsg(""), 4200);
  }, []);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      window.clearTimeout(msgTimer.current);
    };
  }, []);

  const loadLocal = useCallback(async (showLoading: boolean) => {
    const id = ++seq.current;
    if (showLoading) setLoading(true);
    try {
      const [p, s, o, n] = await Promise.all([
        api.getMembershipPlans(),
        api.getMembershipStatus(),
        api.listMembershipOrders(),
        api.listMembershipNotices(),
      ]);
      if (id !== seq.current || !alive.current) return;
      setPlans(p);
      setStatus(s);
      setOrders(o);
      setNotices(n.notices);
      setUnread(n.unread);
      setError("");
    } catch (e) {
      if (id !== seq.current || !alive.current) return;
      setError(String(e));
    } finally {
      if (id === seq.current && alive.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    setDismissed(false);
    setTab("overview");
    setDialog(null);
    void loadLocal(true);
  }, [accountEmail, loadLocal]);

  async function afterChange() {
    await loadLocal(false);
    await onChanged?.();
  }

  async function refreshAll() {
    setBusyKey("refresh");
    try {
      await loadLocal(false);
    } finally {
      setBusyKey("");
    }
  }

  const active = !!status && status.tier !== "free" && status.current_period_end != null && status.current_period_end > Date.now() / 1000;
  const effTier = active && status ? status.tier : "free";
  const left = active && status?.current_period_end ? daysLeft(status.current_period_end) : null;
  const expiring = active && left !== null && left <= 7;
  const unreadList = useMemo(() => notices.filter((n) => n.read_at == null), [notices]);
  const bannerNotice = unreadList[0];

  async function dismissNotice() {
    setDismissed(true);
    show("已收起提示卡，仍可在通知记录中查看");
  }

  async function openNotices() {
    setDialog({ kind: "notices" });
  }

  async function markAllRead() {
    try {
      await api.markAllMembershipNoticesRead();
      const now = Math.floor(Date.now() / 1000);
      setNotices((list) => list.map((n) => (n.read_at == null ? { ...n, read_at: now } : n)));
      setUnread(0);
      setDialog(null);
      show("已标记全部为已读");
      await onChanged?.();
    } catch (e) {
      show(String(e));
    }
  }

  async function markOneRead(id: number) {
    try {
      const r = await api.markMembershipNoticeRead(id);
      const now = Math.floor(Date.now() / 1000);
      setNotices((list) => list.map((n) => (n.id === id && n.read_at == null ? { ...n, read_at: now } : n)));
      setUnread(r.unread);
      if (r.unread === 0) await onChanged?.();
    } catch {
      // 单条已读失败不打断阅读
    }
  }

  async function buy(plan: MembershipPlan, months: number) {
    if (busyKey) return;
    setBusyKey("buy-" + plan.tier + "-" + months);
    try {
      const order = await api.createMembershipOrder(plan.tier, months, idemKey());
      setOrders((list) => [order, ...list.filter((o) => o.order_no !== order.order_no)]);
      setDialog({ kind: "pay", order });
      setTab("overview");
      if (order.status === "paid") {
        // 幂等键撞上已支付订单（极少）：直接按到账处理
        await afterChange();
        setDialog(null);
        notify("支付成功，会员权益已到账");
      }
    } catch (e) {
      show(String(e));
    } finally {
      setBusyKey("");
    }
  }

  async function cancelOrder(orderNo: string, close = false) {
    setBusyKey("cancel-" + orderNo);
    try {
      await api.cancelMembershipOrder(orderNo);
      setOrders((list) => list.map((o) => (o.order_no === orderNo ? { ...o, status: "cancelled" } : o)));
      if (close) setDialog(null);
      show("订单已关闭，未扣款");
    } catch (e) {
      show(String(e));
    } finally {
      setBusyKey("");
    }
  }

  async function orderPaid(order: BillingOrder) {
    setDialog(null);
    await afterChange();
    show(`${order.tier_name}（${order.tier_subtitle}）已到账`);
    notify("支付成功，会员权益已到账");
  }

  if (loading && !status) {
    return <div className="panel cloud-center-empty">正在读取会员信息…</div>;
  }
  if (!status) {
    return (
      <div className="panel membership-placeholder">
        <Info size={16} aria-hidden="true" />
        <span>当前服务暂不支持会员管理{error ? `（${error}）` : "，请先升级云端服务"}。</span>
      </div>
    );
  }

  const ent = status.entitlements;
  const usage = status.usage;
  const source = membershipSource(status);
  const expiredWithoutSub = !active && status.current_period_end != null && status.current_period_end <= Date.now() / 1000;

  return (
    <>
      {msg && (
        <p className="cloud-msg cloud-msg-success" role="status">
          {msg}
        </p>
      )}
      {error && <p className="secondary-alert" role="alert">{error}</p>}
      {bannerNotice && !dismissed && (
        <div className="notice-banner membership-notice" role="status">
          <Bell size={16} aria-hidden="true" />
          <div className="notice-banner-text">
            <strong>{bannerNotice.title}</strong>
            <span>{bannerNotice.body}</span>
          </div>
          <div className="cloud-center-actions">
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => void openNotices()}>
              全部通知{unread > 1 ? `（${unread}）` : ""}
            </button>
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => void dismissNotice()}>
              知道了
            </button>
          </div>
        </div>
      )}

      <section className="membership-card panel" aria-label="当前会员">
        <div className="membership-card-main">
          <div className="membership-tier">
            <span className="membership-tier-badge"><Crown size={18} aria-hidden="true" /></span>
            <div>
              <div className="membership-tier-line">
                <strong>{tierName(effTier)}</strong>
                <span>{tierSub(effTier)}</span>
                {active ? <span className="secondary-badge ok">生效中</span> : <span className="secondary-badge">免费档</span>}
              </div>
              <p>
                {active && status.current_period_end
                  ? `到期时间 ${fmtDate(status.current_period_end)}${left !== null ? ` · 还剩 ${left} 天` : ""} · 到期不自动扣款`
                  : `Free 免费版 · ${summaryLine(ent.cloud_tasks, ent.cloud_accounts, ent.daily_cloud_runs)}`}
              </p>
              {source !== "free" && (
                <p className="membership-source">
                  来源：{sourceLabel(source)}{source === "purchase" || source === "code" ? "（不延长首购资格）" : ""}
                </p>
              )}
              {!status.membership_enabled && (
                <p className="membership-source">会员功能灰度准备中；开关打开前，Free 仍按现有免费版额度执行。</p>
              )}
            </div>
          </div>
          <div className="membership-card-actions">
            <button className="btn btn-primary btn-sm" type="button" onClick={() => setTab("plans")}>
              {active ? "续费 / 升级" : "升级会员"}
            </button>
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => setDialog({ kind: "redeem" })}>
              <Ticket size={14} aria-hidden="true" />兑换会员码
            </button>
          </div>
        </div>
        {expiring && status.current_period_end && (
          <div className="membership-expiring" role="status">
            <CircleAlert size={15} aria-hidden="true" />
            <span>
              {left === 0 ? "会员今天到期" : `会员 ${left} 天后到期`}（{fmtDate(status.current_period_end)}）。到期后回落到 Free：{summaryLine(1, 3, 30)}；超出上限的任务会暂停，由你选择保留项，不静默删除。
            </span>
            <div className="membership-expiring-actions">
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => setTab("plans")}>续费</button>
            </div>
          </div>
        )}
        {expiredWithoutSub && (
          <div className="membership-expiring" role="status">
            <CircleAlert size={15} aria-hidden="true" />
            <span>会员已到期。配置与凭据保留 30 天，续费即可恢复；正在按 Free 规则执行。</span>
          </div>
        )}
        <div className="membership-metrics">
          <Metric label="云端任务" value={`${usage.cloud_tasks} / ${ent.cloud_tasks}`} />
          <Metric label="云端账号" value={`${usage.cloud_accounts} / ${ent.cloud_accounts}`} />
          <Metric label="绑定设备" value={`${usage.devices} / ${ent.devices}`} />
          <Metric label="今日执行" value={`${usage.daily_cloud_runs.used} / ${ent.daily_cloud_runs}`} />
        </div>
        <div className="membership-card-foot">
          <span><BadgeCheck size={14} aria-hidden="true" />本地功能始终免费，不受会员影响</span>
          <div className="membership-card-links">
            <button className="secondary-link" type="button" onClick={() => setTab("orders")}>订单记录</button>
            <button className="secondary-link" type="button" onClick={() => void openNotices()}>
              通知记录{unread > 0 ? `（${unread} 未读）` : ""}
            </button>
            <button className="secondary-link" type="button" onClick={() => void refreshAll()} disabled={!!busyKey}>
              {busyKey === "refresh" ? "刷新中…" : "刷新会员信息"}
            </button>
          </div>
        </div>
      </section>

      {tab === "plans" && (
        <PlanCompare
          plans={plans}
          status={status}
          currentTier={effTier}
          active={active}
          busyKey={busyKey}
          onBuy={(p, months) => void buy(p, months)}
          onRedeem={() => setDialog({ kind: "redeem" })}
          onClose={() => setTab("overview")}
        />
      )}
      {tab === "orders" && (
        <OrdersTable
          orders={orders}
          busyKey={busyKey}
          onReopen={(order) => setDialog({ kind: "pay", order })}
          onCancel={(orderNo) => void cancelOrder(orderNo)}
          onClose={() => setTab("overview")}
        />
      )}

      <UsageCard status={status} />

      {effTier === "free" && tab === "overview" && (
        <div className="panel membership-upgrade-hint">
          <div>
            <strong>需要更多云端托管任务？</strong>
            <p>Free 可保留 {ent.cloud_tasks} 个云端任务；升级后可同时托管更多任务、账号与设备。到期不自动续费。</p>
          </div>
          <button className="btn btn-primary btn-sm" type="button" onClick={() => setTab("plans")}>
            查看套餐
          </button>
        </div>
      )}

      {dialog?.kind === "pay" && (
        <PayDialog
          order={dialog.order}
          status={status}
          onDismiss={() => setDialog(null)}
          onCloseOrder={() => void cancelOrder(dialog.order.order_no, true)}
          onPaid={() => void orderPaid(dialog.order)}
          busy={busyKey === "cancel-" + dialog.order.order_no}
          onPaidChange={() => void loadLocal(false)}
          onExpired={(fresh) => {
            setOrders((list) => list.map((o) => (o.order_no === fresh.order_no ? fresh : o)));
            show("订单已过期，请重新下单");
          }}
        />
      )}
      {dialog?.kind === "redeem" && (
        <RedeemDialog
          onClose={() => setDialog(null)}
          onRedeemed={(preview) => {
            setDialog(null);
            show("兑换成功，会员权益已到账");
            void afterChange();
            void preview;
          }}
        />
      )}
      {dialog?.kind === "notices" && (
        <NoticesDialog
          notices={notices}
          onClose={() => setDialog(null)}
          onRead={markOneRead}
          onReadAll={() => void markAllRead()}
        />
      )}
    </>
  );
}

function summaryLine(tasks: number, accounts: number, runs: number): string {
  return `${tasks} 个云端任务 / ${accounts} 个云端账号 / 每日 ${runs} 次`;
}

function Metric({ label, value }: { label: string; value: string }) {
  return (
    <div className="membership-metric">
      <span>{label}</span>
      <strong>{value}</strong>
    </div>
  );
}

function PlanCompare({
  plans,
  status,
  currentTier,
  active,
  busyKey,
  onBuy,
  onRedeem,
  onClose,
}: {
  plans: MembershipPlan[];
  status: MembershipStatus;
  currentTier: string;
  active: boolean;
  busyKey: string;
  onBuy: (plan: MembershipPlan, months: number) => void;
  onRedeem: () => void;
  onClose: () => void;
}) {
  const [months, setMonths] = useState(1);
  const [showFaq, setShowFaq] = useState(false);
  const period = periodOf(months);
  const firstOk = firstEligible(status, months);
  const ordered = useMemo(() => [...plans].sort((a, b) => a.sort_order - b.sort_order), [plans]);

  return (
    <section className="panel membership-plans" id="membership-plans-anchor" aria-label="套餐比较">
      <div className="membership-plans-head">
        <div>
          <h2>选择套餐</h2>
          <p>预付到期不自动扣款；首购特价只限首单月付。权益由服务端判定，升级后立即生效。</p>
        </div>
        <div className="secondary-options" role="group" aria-label="付费周期">
          {PERIODS.map((p) => (
            <button key={p.months} type="button" aria-pressed={months === p.months} onClick={() => setMonths(p.months)}>
              {p.label}
              {p.discount ? <small> · {p.discount}</small> : null}
            </button>
          ))}
          <button type="button" onClick={onClose} aria-label="收起套餐比较">收起</button>
        </div>
      </div>
      <div className="membership-plan-grid">
        {ordered.map((plan) => {
          const paid = plan.tier !== "free";
          const isCurrent = plan.tier === currentTier;
          const p = plan.periods.find((x) => x.months === months);
          const price = p?.price_cents ?? 0;
          const first = firstOk ? (p?.first_price_cents ?? null) : null;
          const perMonth = months > 1 ? Math.round(price / months) : plan.monthly_price_cents;
          const higher = tierRank(plan.tier) <= tierRank(currentTier);
          const featured = plan.tier === "plus";
          const disabled = !status.membership_enabled || higher || busyKey === "buy-" + plan.tier + "-" + months;
          return (
            <article key={plan.tier} className={"membership-plan" + (featured ? " is-featured" : "") + (isCurrent ? " is-current" : "")}>
              {featured && <span className="membership-plan-flag">主流推荐</span>}
              {isCurrent && <span className="membership-plan-flag is-current">当前</span>}
              <header>
                <h3>{plan.name} <small>{plan.subtitle}</small></h3>
                <p>{planBlurb(plan.tier)}</p>
              </header>
              <div className="membership-price">
                {paid ? (
                  p ? (
                    <>
                      <strong>{yuan(first ?? price)}</strong>
                      <span>{months > 1 ? ` / ${period.short}` : " / 月"}</span>
                      {first != null && price !== first && <del>{yuan(price)}</del>}
                    </>
                  ) : (
                    <strong>—</strong>
                  )
                ) : (
                  <strong>¥0</strong>
                )}
              </div>
              <p className="membership-price-note">
                {paid
                  ? !p
                    ? "暂不支持该周期"
                    : first != null
                      ? "首购特价 · 首单月付"
                      : months > 1
                        ? `约 ${yuan(perMonth)} / 月${period.discount ? ` · ${period.discount}` : ""}`
                        : "月付原价"
                  : "永久免费"}
              </p>
              <ul>
                <li><Check size={14} aria-hidden="true" />{plan.max_tasks} 个云端托管任务</li>
                <li><Check size={14} aria-hidden="true" />{plan.max_accounts} 个云端账号</li>
                <li><Check size={14} aria-hidden="true" />{plan.max_devices} 台绑定设备</li>
                <li><Check size={14} aria-hidden="true" />每日 {plan.daily_runs} 次云端执行</li>
                <li><Check size={14} aria-hidden="true" />日志保留 {plan.log_retention_days} 天</li>
                {plan.webhook && <li><Check size={14} aria-hidden="true" />Webhook 通知</li>}
                {plan.batch_create && <li><Check size={14} aria-hidden="true" />多账号批量创建</li>}
                {plan.support_hours > 0 && <li><Check size={14} aria-hidden="true" />人工支持 {plan.support_hours} 小时内</li>}
              </ul>
              {paid ? (
                <button
                  className={"btn btn-sm " + (!isCurrent && featured ? "btn-primary" : "btn-ghost")}
                  type="button"
                  disabled={disabled}
                  title={!status.membership_enabled ? "会员功能尚未开放" : undefined}
                  onClick={() => onBuy(plan, months)}
                >
                  {!status.membership_enabled
                    ? "暂未开放"
                    : busyKey === "buy-" + plan.tier + "-" + months
                      ? "下单中…"
                      : higher
                        ? "当前档位更高"
                        : isCurrent
                          ? "续费此档"
                          : `订阅 ${plan.name}`}
                </button>
              ) : (
                <button className="btn btn-ghost btn-sm" type="button" disabled>
                  {isCurrent ? "当前档位" : "免费档"}
                </button>
              )}
            </article>
          );
        })}
      </div>
      <div className="membership-plans-foot">
        <button className="btn btn-ghost btn-sm" type="button" onClick={() => setShowFaq((v) => !v)} aria-pressed={showFaq}>
          {showFaq ? "隐藏说明" : "查看权益说明"}
        </button>
        <p>
          首购价仅首单月付且退款不恢复；后续续费按牌价。
          <button className="secondary-link" type="button" onClick={onRedeem}>有兑换码？去兑换</button>
        </p>
      </div>
      {showFaq && (
        <dl className="membership-faq">
          <div><dt>怎么续费？</dt><dd>预付到期不自动扣款；到期前 7 天起在云端中心与通知记录提醒，由你主动续费。续费从当前有效期末顺延，过期后从支付确认时刻起算。</dd></div>
          <div><dt>到期会怎样？</dt><dd>回落到 Free：1 个云端任务 / 3 个账号 / 30 次每日执行。超出上限的云端任务会暂停并让你选择保留项，配置与凭据保留 30 天，不静默删除。</dd></div>
          <div><dt>怎么退款？</dt><dd>购买后 7 天内、未产生云端执行可申请人工退款，全额退；首版不提供票据。退款不恢复首购资格。</dd></div>
          <div><dt>怎么付款？</dt><dd>支付宝扫码，按订单页显示的金额付款（含几分钱唯一偏移）；服务端查账到账后自动开通，通常 1–2 分钟，最晚 10 分钟。</dd></div>
        </dl>
      )}
      {active && currentTier !== "free" && (
        <p className="cloud-center-empty">当前为 {tierName(currentTier)}（{tierSub(currentTier)}），续费从当前有效期顺延。</p>
      )}
    </section>
  );
}

function UsageCard({ status }: { status: MembershipStatus }) {
  const ent = status.entitlements;
  const u = status.usage;
  const rows = [
    { label: "云端任务", used: u.cloud_tasks, limit: ent.cloud_tasks },
    { label: "云端账号（按凭据条数）", used: u.cloud_accounts, limit: ent.cloud_accounts },
    { label: "绑定设备", used: u.devices, limit: ent.devices },
    { label: "今日执行", used: u.daily_cloud_runs.used, limit: ent.daily_cloud_runs },
  ];
  const anyWarn = rows.some((r) => r.limit > 0 && r.used / r.limit >= 0.8);
  return (
    <section className="panel membership-usage" aria-label="额度用量">
      <div className="membership-usage-head">
        <div>
          <h2>当前额度用量</h2>
          <p>账号按凭据条数计（一条凭据 = 一个账号名额）；每日执行按北京时间业务日重置。</p>
        </div>
      </div>
      <div className="membership-usage-grid">
        {rows.map((row) => {
          const pct = row.limit > 0 ? Math.min(100, Math.round((row.used / row.limit) * 100)) : 100;
          const warn = pct >= 80;
          return (
            <div key={row.label} className="membership-usage-row">
              <span>{row.label}</span>
              <div className="membership-bar" role="progressbar" aria-valuenow={row.used} aria-valuemax={row.limit} aria-label={row.label}>
                <i style={{ width: `${pct}%` }} className={warn ? "is-warn" : ""} />
              </div>
              <strong className={warn ? "is-warn" : ""}>{row.used} / {row.limit}</strong>
            </div>
          );
        })}
      </div>
      {anyWarn && (
        <p className="membership-usage-warn" role="status">
          <Info size={14} aria-hidden="true" />
          今日执行额度已用 80% 以上，北京时间次日 00:00 重置；超出后今日不再新建云端作业，已排队的不受影响。
        </p>
      )}
    </section>
  );
}

function OrdersTable({
  orders,
  busyKey,
  onReopen,
  onCancel,
  onClose,
}: {
  orders: BillingOrder[];
  busyKey: string;
  onReopen: (order: BillingOrder) => void;
  onCancel: (orderNo: string) => void;
  onClose: () => void;
}) {
  const now = Date.now() / 1000;
  return (
    <section className="panel cloud-list membership-orders" aria-label="订单记录">
      <h2>订单记录 <button className="secondary-link" type="button" onClick={onClose}>收起</button></h2>
      {orders.length === 0 ? (
        <p className="cloud-center-empty">还没有订单。选择套餐后会在下单页看到支付宝扫码与唯一应付金额。</p>
      ) : (
        <div className="membership-table-wrap">
          <table className="membership-table">
            <thead>
              <tr><th>订单号</th><th>套餐</th><th>周期</th><th>实付</th><th>状态</th><th>创建时间</th><th /></tr>
            </thead>
            <tbody>
              {orders.map((o) => {
                const pending = orderPending(o, now);
                const label = o.status === "pending" && !pending ? "已过期" : orderStatusLabel(o.status);
                const badge = o.status === "paid" ? "ok" : pending ? "warn" : "";
                return (
                  <tr key={o.order_no}>
                    <td><code>{o.order_no}</code></td>
                    <td>{tierName(o.tier)} {tierSub(o.tier)}</td>
                    <td>{monthsLabel(o.months)}</td>
                    <td>{yuan(o.pay_cents)}{o.price_kind === "first" ? <span className="tag tag-warn">首购</span> : null}</td>
                    <td><span className={"secondary-badge " + badge}>{label}</span></td>
                    <td>{fmtDateTime(o.created_at)}</td>
                    <td>
                      {pending && (
                        <span className="membership-row-actions">
                          <button className="btn btn-ghost btn-sm" type="button" onClick={() => onReopen(o)}>继续支付</button>
                          <button className="btn btn-ghost btn-sm" type="button" disabled={busyKey === "cancel-" + o.order_no} onClick={() => onCancel(o.order_no)}>关闭</button>
                        </span>
                      )}
                      {o.status === "paid" && <span className="muted">实付 {yuan(o.pay_cents)}</span>}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      <p className="membership-orders-note">7 天内未产生云端执行的已支付订单可申请人工退款；没有「取消自动续费」入口，因为首版不自动扣款。</p>
    </section>
  );
}

function PayDialog({
  order,
  status,
  busy,
  onDismiss,
  onCloseOrder,
  onPaid,
  onPaidChange,
  onExpired,
}: {
  order: BillingOrder;
  status: MembershipStatus;
  busy: boolean;
  onDismiss: () => void;
  onCloseOrder: () => void;
  onPaid: () => void;
  onPaidChange: () => void;
  onExpired: (fresh: BillingOrder) => void;
}) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  const [copied, setCopied] = useState(false);
  const [waited, setWaited] = useState(0);
  const [checking, setChecking] = useState(false);
  const [pollError, setPollError] = useState("");
  const [fresh, setFresh] = useState<BillingOrder>(order);
  const done = useRef(false);
  const expiredHandled = useRef(false);

  // 每秒刷新剩余时间
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => window.clearInterval(t);
  }, []);

  const remaining = Math.max(0, fresh.expires_at - now);
  const expired = fresh.status !== "pending" || remaining <= 0;

  // 2.5 秒轮询一次订单状态；到账/过期/关闭由服务端状态驱动
  useEffect(() => {
    if (done.current) return;
    let cancelled = false;
    async function poll() {
      if (done.current || cancelled) return;
      try {
        const next = await api.getMembershipOrder(order.order_no);
        if (cancelled || done.current) return;
        setPollError("");
        setFresh(next);
        if (next.status === "paid") {
          done.current = true;
          onPaid();
        } else if ((next.status === "expired" || next.status === "cancelled") && !expiredHandled.current) {
          expiredHandled.current = true;
          onExpired(next);
        }
      } catch (e) {
        if (!cancelled) setPollError(String(e));
      }
    }
    const timer = window.setInterval(() => {
      setWaited((v) => v + 1);
      void poll();
    }, 2500);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [order.order_no, onPaid, onExpired]);

  // 兜底：本地倒计时归零后立刻查一次，服务端已过期就关闭提示
  useEffect(() => {
    if (remaining <= 0 && !done.current && !expiredHandled.current && fresh.status === "pending") {
      api
        .getMembershipOrder(order.order_no)
        .then((next) => {
          if (next.status === "paid") {
            done.current = true;
            onPaid();
          } else if (next.status === "expired" || next.status === "cancelled") {
            expiredHandled.current = true;
            onExpired(next);
          }
        })
        .catch(() => {});
    }
  }, [remaining, fresh.status, order.order_no, onPaid, onExpired]);

  async function checkNow() {
    if (checking || done.current) return;
    setChecking(true);
    try {
      const next = await api.getMembershipOrder(order.order_no);
      setFresh(next);
      setPollError("");
      setWaited(0);
      if (next.status === "paid") {
        done.current = true;
        onPaid();
      } else if (next.status === "expired" || next.status === "cancelled") {
        expiredHandled.current = true;
        onExpired(next);
      } else {
        onPaidChange();
      }
    } catch (e) {
      setPollError(String(e));
    } finally {
      setChecking(false);
    }
  }

  async function copy() {
    const text = (fresh.pay_cents / 100).toFixed(2);
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  }

  const target = projectedEnd(status.current_period_end, fresh.months);
  const qr = status.alipay_qr || "";
  const diff = fresh.pay_cents - fresh.list_price_cents;

  return (
    <BaseDialog className="location-dialog membership-pay-dialog" aria-label="订单支付" onDismiss={onDismiss}>
      <div className="membership-pay">
        <header className="membership-pay-head">
          <div>
            <h2>扫码支付</h2>
            <p>订单 {fresh.order_no} · {fresh.tier_name}（{fresh.tier_subtitle}）· {monthsLabel(fresh.months)}</p>
          </div>
          <button className="icon-btn" type="button" aria-label="收起支付窗口" onClick={onDismiss}><X size={16} /></button>
        </header>
        <div className="membership-pay-body">
          <div className="membership-pay-qr">
            {qr ? (
              <img src={qr} alt="支付宝收款码" width={188} height={188} style={{ borderRadius: 8 }} />
            ) : (
              <div className="membership-qr-missing" role="note">
                <Info size={18} aria-hidden="true" />
                <span>云端尚未配置收款码图片。请按下方金额向管理员提供的支付宝收款码付款，并保留交易号。</span>
              </div>
            )}
          </div>
          <div className="membership-pay-info">
            <div className="membership-amount">
              <span>本单应付</span>
              <strong>{yuan(fresh.pay_cents)}</strong>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copy()}>
                {copied ? <Check size={14} /> : <Copy size={14} />}{copied ? "已复制金额" : "复制金额"}
              </button>
            </div>
            <p className="membership-pay-warn">
              <CircleAlert size={15} aria-hidden="true" />
              必须按显示金额付款。末尾几分钱是本订单的唯一标识，多付、少付或扫旧码会进入人工核对，不会自动开通。
            </p>
            <dl>
              <div><dt>套餐</dt><dd>{fresh.tier_name}（{fresh.tier_subtitle}）</dd></div>
              <div><dt>时长</dt><dd>{monthsLabel(fresh.months)}</dd></div>
              <div><dt>牌价</dt><dd>{fresh.price_kind === "first" ? `首购 ${yuan(fresh.list_price_cents)}` : yuan(fresh.list_price_cents)}</dd></div>
              <div><dt>含识别尾差</dt><dd>+{yuan(Math.max(0, diff))}（用于唯一匹配到账）</dd></div>
              <div>
                <dt>预计到期</dt>
                <dd>{fmtDateTime(target)}</dd>
              </div>
              <div><dt>续费</dt><dd>到期不自动扣款</dd></div>
            </dl>
          </div>
        </div>
        <div className="membership-pay-status" role="status">
          <div>
            {waited < 3 ? (
              <><Clock3 size={15} aria-hidden="true" /><span>正在确认付款… 请用支付宝扫码支付，付款后自动到账 {yuan(fresh.pay_cents)}</span></>
            ) : (
              <><RefreshCw size={15} aria-hidden="true" className="membership-spin" /><span>正在确认付款… 已等待 {waited} 秒，通常 1–2 分钟到账，最晚 10 分钟</span></>
            )}
          </div>
          <span className="membership-pay-timer">
            {expired ? "订单已过期" : `订单剩余 ${clock(remaining)}`}
          </span>
        </div>
        <footer className="membership-pay-foot">
          <p>
            已付款但没到账？提供支付宝交易号或付款时间，由管理员人工核对。
            {pollError && <span className="is-error"> · 查询失败：{pollError}</span>}
          </p>
          <div className="cloud-access-actions">
            <button className="btn btn-ghost" type="button" onClick={onCloseOrder} disabled={busy || expired}>
              {busy ? "关闭中…" : "关闭订单"}
            </button>
            <button className="btn btn-primary" type="button" onClick={() => void checkNow()} disabled={checking || expired}>
              {checking ? "查询中…" : "我已完成付款"}
            </button>
          </div>
        </footer>
      </div>
    </BaseDialog>
  );
}

function RedeemDialog({
  onClose,
  onRedeemed,
}: {
  onClose: () => void;
  onRedeemed: (preview: RedeemPreview) => void;
}) {
  const [code, setCode] = useState("");
  const [step, setStep] = useState<"input" | "preview">("input");
  const [preview, setPreview] = useState<RedeemPreview | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState("");

  async function check(e?: React.FormEvent) {
    e?.preventDefault();
    const v = code.trim();
    if (!v) {
      setError("请输入兑换码");
      return;
    }
    setBusy("check");
    setError("");
    try {
      const p = await api.previewRedeemCode(v);
      setPreview(p);
      setStep("preview");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy("");
    }
  }

  async function confirm() {
    setBusy("redeem");
    setError("");
    try {
      const p = await api.redeemMembershipCode(code.trim());
      onRedeemed(p);
    } catch (err) {
      setError(String(err));
      setBusy("");
    }
  }

  return (
    <BaseDialog className="location-dialog confirm-dialog membership-redeem-dialog" aria-label="兑换会员码" onDismiss={onClose} blocked={busy === "redeem"}>
      <div className="panel cloud-login-card">
        <h2>兑换会员码</h2>
        {step === "input" || !preview ? (
          <>
            <p>输入你拿到的会员兑换码。先查看将兑换的套餐、时长和新的到期日，再确认兑换。</p>
            <form onSubmit={(e) => void check(e)}>
              <label className="cloud-login-field">
                <span>兑换码</span>
                <input
                  value={code}
                  onChange={(e) => setCode(e.target.value.toUpperCase())}
                  placeholder="如 AB12CD34EF"
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={!!error}
                />
              </label>
              {error && <p className="cloud-error" role="alert">{error}</p>}
              <p className="hint">预览不会占用兑换码；确认兑换后立即到账，不可撤销。</p>
              <div className="cloud-access-actions">
                <button className="btn btn-ghost" type="button" onClick={onClose}>取消</button>
                <button className="btn btn-primary" type="submit" disabled={busy === "check"}>
                  {busy === "check" ? "校验中…" : "预览"}
                </button>
              </div>
            </form>
          </>
        ) : (
          <>
            <p>{preview.already_redeemed ? "这个码你已经兑换过，权益已到账。" : "兑换码有效。确认后立即到账，不可撤销。"}</p>
            <div className="membership-redeem-preview">
              <div><span>兑换的套餐</span><strong>{preview.name}（{preview.subtitle}）</strong></div>
              <div><span>增加时长</span><strong>{durationLabel(preview.months, preview.days)}</strong></div>
              <div><span>当前到期</span><strong>{preview.current_period_end ? fmtDateTime(preview.current_period_end) : "无（当前为 Free）"}</strong></div>
              <div><span>新的到期</span><strong>{fmtDateTime(preview.new_period_end)}</strong></div>
            </div>
            <p className="hint">兑换码权益按自然月顺延；同一用户经兑换码累计不超过 365 天。</p>
            {error && <p className="cloud-error" role="alert">{error}</p>}
            <div className="cloud-access-actions">
              <button className="btn btn-ghost" type="button" onClick={() => { setStep("input"); setPreview(null); setError(""); }} disabled={busy === "redeem"}>
                返回修改
              </button>
              <button className="btn btn-primary" type="button" onClick={() => void confirm()} disabled={busy === "redeem" || preview.already_redeemed}>
                {busy === "redeem" ? "兑换中…" : preview.already_redeemed ? "已兑换" : "确认兑换"}
              </button>
            </div>
          </>
        )}
      </div>
    </BaseDialog>
  );
}

function NoticesDialog({
  notices,
  onClose,
  onRead,
  onReadAll,
}: {
  notices: MembershipNotice[];
  onClose: () => void;
  onRead: (id: number) => void;
  onReadAll: () => void;
}) {
  const unread = notices.filter((n) => n.read_at == null).length;
  return (
    <BaseDialog className="location-dialog confirm-dialog membership-notices-dialog" aria-label="通知记录" onDismiss={onClose}>
      <div className="panel cloud-login-card membership-notice-card">
        <h2>通知记录</h2>
        <p>会员相关通知保留在这里，以后也能查到。{unread > 0 ? `还有 ${unread} 条未读。` : ""}</p>
        {notices.length === 0 ? (
          <p className="cloud-center-empty">还没有通知。</p>
        ) : (
          <ul className="membership-notice-list">
            {notices.map((n) => (
              <li key={n.id} className={n.read_at == null ? "is-unread" : ""}>
                <div>
                  <strong>{n.title}</strong>
                  <span>{fmtDateTime(n.created_at)}</span>
                </div>
                <p>{n.body}</p>
                {n.read_at == null && (
                  <button className="secondary-link" type="button" onClick={() => onRead(n.id)}>标为已读</button>
                )}
              </li>
            ))}
          </ul>
        )}
        <div className="cloud-access-actions">
          <button className="btn btn-ghost" type="button" onClick={onClose}>关闭</button>
          <button className="btn btn-primary" type="button" onClick={onReadAll} disabled={unread === 0}>
            全部标为已读
          </button>
        </div>
      </div>
    </BaseDialog>
  );
}
