import { dispatch as petEvent } from "../../agent/petStore";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  BadgeCheck,
  Bell,
  Check,
  ChevronDown,
  ReceiptText,
  CircleAlert,
  Clock3,
  Copy,
  Info,
  RefreshCw,
  Ticket,
  X,
} from "lucide-react";
import { api, type BillingAppeal, type BillingOrder, type ClaimCandidate, type MembershipDowngrade, type MembershipEvent, type MembershipNotice, type MembershipPlan, type MembershipStatus, type MyCompensation, type RedeemPreview } from "../../api";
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
  orderClaimable,
  orderDuplicateClaimable,
  orderPending,
  orderStatusLabel,
  periodPriceCents,
  projectedEnd,
  sourceLabel,
  tierName,
  tierSub,
  isLegacyTier,
  type RenewalQuote,
  membershipActive,
  yuan,
} from "./membershipModel";
import MembershipReferral from "./MembershipReferral";
import { MembershipOverview } from "./MembershipOverview";
import MembershipPlans from "./MembershipPlans";
import "./secondary.css";
import "./membership.css";
import "./membership-center.css";

interface Props {
  onOpenLogs?: () => void;
  accountEmail: string;
  /** 账号变化或操作完成后刷新云端中心（顶部账号条、未读角标） */
  onChanged?: () => void | Promise<void>;
  /** 从任务卡超额引导跳来的任务名；付款/兑换到账后据此回到原任务 */
  returnTaskName?: string | null;
  onReturnTask?: () => void;
  notify: (text: string) => void;
  /** 初始展开的分区：弹框升级入口直接落在套餐比较 */
  inline?: boolean;
  initialTab?: Tab;
  /** 打开时直接弹出内部弹窗：概览链接「兑换会员码」「通知记录」直达 */
  initialDialog?: "redeem" | "notices";
  /** 打开后按当前档月付价直接下单（到期提醒条的一键续费；每次打开只执行一次） */
  autoRenew?: RenewalQuote;
}

type Tab = "overview" | "plans" | "orders" | "referral";
type Dialog = null | { kind: "pay"; order: BillingOrder } | { kind: "redeem" } | { kind: "notices" } | { kind: "appeal"; appeal: { kind: "refund_request" | "not_credited"; order?: BillingOrder } };

function idemKey(): string {
  const buf = new Uint8Array(12);
  crypto.getRandomValues(buf);
  return [...buf].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** 会员中心：通知横幅、会员卡、套餐比较、订单记录、额度用量与支付/兑换/通知弹窗。 */
export default function MembershipPart({ inline, onOpenLogs, accountEmail, onChanged, returnTaskName, onReturnTask, notify, initialTab = "overview", initialDialog, autoRenew }: Props) {
  const [plans, setPlans] = useState<MembershipPlan[]>([]);
  const [status, setStatus] = useState<MembershipStatus | null>(null);
  const [downgrade, setDowngrade] = useState<MembershipDowngrade | null>(null);
  const [appeals, setAppeals] = useState<BillingAppeal[]>([]);
  const [keepIds, setKeepIds] = useState<string[]>([]);
  const [orders, setOrders] = useState<BillingOrder[]>([]);
  const [notices, setNotices] = useState<MembershipNotice[]>([]);
  const [unread, setUnread] = useState(0);
  /** 会员有效期变化明细（购买、兑换、赠送、补偿、调整等），在通知记录里查看（方案 §9.3） */
  const [history, setHistory] = useState<MembershipEvent[]>([]);
  /** 我收到的故障补偿记录（方案 §3.12），在通知记录里查看 */
  const [compensations, setCompensations] = useState<MyCompensation[]>([]);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [tab, setTab] = useState<Tab>(initialTab);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [dismissed, setDismissed] = useState(false);
  const [msg, setMsg] = useState("");
  const [busyKey, setBusyKey] = useState("");
  const msgTimer = useRef<number | undefined>(undefined);
  const seq = useRef(0);
  const alive = useRef(true);
  const header = useRef<HTMLElement>(null);
  const [preferredTier, setPreferredTier] = useState<string>();
  const [referralRefresh, setReferralRefresh] = useState(0);
  const lastTabRef = useRef<Tab>(initialTab);
  const renewRequested = useRef(false);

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
      const [p, s, o, n, d, ap, hist, comp] = await Promise.all([
        api.getMembershipPlans(),
        api.getMembershipStatus(),
        api.listMembershipOrders(),
        api.listMembershipNotices(),
        api.getMembershipDowngrade().catch(() => null),
        api.listBillingAppeals().catch(() => []),
        api.getMembershipHistory().catch(() => ({ items: [] })),
        api.listMyCompensations().catch(() => ({ items: [], now: 0 })),
      ]);
      if (id !== seq.current || !alive.current) return;
      setPlans(p);
      setStatus(s);
      setOrders(o);
      setNotices(n.notices);
      setUnread(n.unread);
      setDowngrade(d);
      setAppeals(ap);
      setHistory(hist.items);
      setCompensations(comp.items);
      // 默认把当前保留名单带出来
      setKeepIds(d ? d.tasks.filter((t) => t.kept).map((t) => t.local_id) : []);
      setError("");
    } catch (e) {
      if (id !== seq.current || !alive.current) return;
      setError(String(e));
    } finally {
      if (id === seq.current && alive.current) setLoading(false);
    }
  }, []);

  // 支付弹窗里手动点「我已支付」后的轻量刷新：只刷状态、订单与通知，不重拉 8 个接口
  const statusSeq = useRef(0);
  const loadStatus = useCallback(async () => {
    const id = ++statusSeq.current;
    try {
      const [s, o, n] = await Promise.all([
        api.getMembershipStatus(),
        api.listMembershipOrders(),
        api.listMembershipNotices(),
      ]);
      if (id !== statusSeq.current || !alive.current) return;
      setStatus(s);
      setOrders(o);
      setNotices(n.notices);
      setUnread(n.unread);
    } catch {
      // 轻量刷新失败不覆盖已有内容，弹窗内的轮询会继续尝试
    }
  }, []);

  useEffect(() => {
    setDismissed(false);
    setPreferredTier(undefined);
    // 账号切换或首次加载时回到入口指定的分区：页面默认概览，弹框升级入口直接落到套餐比较
    setTab(initialTab);
    lastTabRef.current = initialTab;
    setDialog(null);
    void loadLocal(true);
  }, [accountEmail, loadLocal, initialTab]);

  function scrollToTab() {
    const main = header.current?.closest(inline ? ".shell-main" : ".membership-upgrade-body");
    if (main) main.scrollTop = 0;
  }

  useEffect(() => {
    if (tab === lastTabRef.current) return;
    lastTabRef.current = tab;
    scrollToTab();
  }, [tab]);
  // 已经停在该分区时再点一次入口也要滚回区块：只 setTab 不会有任何变化，看起来像坏了
  function goTab(next: Tab) {
    if (next !== "plans") setPreferredTier(undefined);
    if (next === tab) {
      scrollToTab();
      return;
    }
    setTab(next);
  }

  // 概览里的「兑换会员码」「通知记录」入口：弹框打开后直接落到对应弹窗
  const handledDialogRef = useRef("");
  useEffect(() => {
    if (!initialDialog || !status) return;
    const key = `${accountEmail}|${initialDialog}`;
    if (handledDialogRef.current === key) return;
    handledDialogRef.current = key;
    setDialog(initialDialog === "redeem" ? { kind: "redeem" } : { kind: "notices" });
  }, [initialDialog, status, accountEmail]);

  // 摘要与会员页分开读取，不能用刷新后的另一档、另一价格替用户下单。
  useEffect(() => {
    if (!autoRenew || !status || renewRequested.current) return;
    renewRequested.current = true;
    const plan = plans.find(p => p.tier === autoRenew.tier);
    if (!status.membership_enabled || !membershipActive(status) || !plan || status.tier !== autoRenew.tier ||
        status.current_period_end !== autoRenew.periodEnd ||
        periodPriceCents(plan, 1, firstEligible(status, 1)) !== autoRenew.cents) {
      goTab("plans");
      show("会员状态或套餐已变化，请重新确认续费方案");
      return;
    }
    void buy(plan, 1);
  }, [autoRenew, status, plans, show]);

  async function afterChange() {
    setPreferredTier(undefined);
    await loadLocal(false);
    await onChanged?.();
  }

  async function refreshAll() {
    setBusyKey("refresh");
    if (tab === "referral") setReferralRefresh((value) => value + 1);
    try {
      await loadLocal(false);
    } finally {
      setBusyKey("");
    }
  }

  const active = membershipActive(status);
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
        petEvent({ type: "result", ok: true, now: Date.now() });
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

  function toggleKeep(localId: string) {
    setKeepIds((cur) => {
      const has = cur.includes(localId);
      if (has) return cur.filter((x) => x !== localId);
      const limit = downgrade?.limit_tasks ?? 0;
      if (cur.length >= limit) {
        show(`当前档位可保留 ${limit} 个云端任务，请先取消一个再选`);
        return cur;
      }
      return [...cur, localId];
    });
  }

  async function saveKeep() {
    if (busyKey) return;
    setBusyKey("keep");
    try {
      const r = await api.setMembershipKeep(keepIds);
      if (r.state) {
        setDowngrade(r.state);
        setKeepIds(r.state.tasks.filter((t) => t.kept).map((t) => t.local_id));
      }
      show(`已保存保留项：保留 ${r.kept} 个云端任务，${r.paused} 个超出上限的任务暂停`);
      await onChanged?.();
    } catch (e) {
      show(String(e));
    } finally {
      setBusyKey("");
    }
  }

  async function orderPaid(order: BillingOrder) {
    setDialog(null);
    await afterChange();
    petEvent({ type: "result", ok: true, now: Date.now() });
    show(`${order.tier_name}（${order.tier_subtitle}）已到账`);
    notify("支付成功，会员权益已到账");
    if (returnTaskName) {
      // 从任务卡超额引导来的：款项到账后直接回到那张卡，不用用户再找一遍
      onReturnTask?.();
    }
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
  const gift = status.register_gift ?? null;
  const giftLabel = gift?.suspended ? "（已暂停）"
    : !gift || gift.active ? ""
    : gift.end_at > Date.now() / 1000 ? "（尚未生效）" : "（已结束）";
  const expiredWithoutSub = !active && status.current_period_end != null && status.current_period_end <= Date.now() / 1000;
  // 会员到期提示：旧服务端只靠 current_period_end；新服务端还会在降级状态里给出 expired_at / keep_until
  // 管理员永久档没有到期时间，不算「到期回落」
  const expiredHint = !active && !isLegacyTier(status.tier) && (expiredWithoutSub || downgrade?.expired_at != null);
  const suspended = status.suspended === true;
  // 暂停说明由管理员自由填写，过长时截断展示、悬浮看全文，避免撑破提示条
  const suspendNote = (status.suspended_note ?? "").trim();
  const suspendNoteShown = suspendNote.length > 120 ? `${suspendNote.slice(0, 120)}…` : suspendNote;
  // 到期后受影响的任务与账号（云端降级状态与到期通知同一口径）
  const expiryWillPause = downgrade?.expiry_will_pause;
  const expiryAffectedAccounts = downgrade?.expiry_affected_accounts ?? 0;
  const expiryAccounts = downgrade?.expiry_accounts ?? usage.cloud_accounts;
  const expiryTierLabel = downgrade?.expiry_tier_name ?? "Free（免费版）";
  const expiryLine =
    downgrade?.expiry_limit_tasks != null
      ? summaryLine(downgrade.expiry_limit_tasks, downgrade.expiry_limit_accounts ?? 3, downgrade.expiry_limit_runs ?? 30)
      : summaryLine(1, 3, 30);
  // 队列里的待生效区间（方案 §3.13）：与当前到期日分开展示
  const pendingPeriods = (status.periods ?? []).filter((p) => p.pending);
  // 到期提醒条的一键续费：当前档位 1 个月应付价（首购期内取首购价）
  const renewPlan = plans.find((p) => p.tier === effTier);
  const renewCents = periodPriceCents(renewPlan, 1, firstEligible(status, 1));

  return (
    <>
      <div className="ma">
        <header className="page-head" ref={header}>
          {inline && <h1 className="workspace-title">会员中心</h1>}
          <div className="ma-line">
            <button className="btn btn-sm btn-ghost" onClick={() => void openNotices()}>
              <Bell size={14} />
              通知记录{unread > 0 && <b>{unread}</b>}
            </button>
            <button className="btn btn-sm btn-ghost" onClick={() => setDialog({ kind: "redeem" })}>
              <Ticket size={14} />
              兑换会员码
            </button>
            <button
              className="btn btn-sm btn-ghost"
              aria-label="刷新会员信息"
              disabled={!!busyKey}
              onClick={() => void refreshAll()}
            >
              <RefreshCw size={14} />
              {busyKey === "refresh" && "刷新中…"}
            </button>
          </div>
        </header>
        {inline && returnTaskName && <p className="hint">升级会员后，回到「{returnTaskName}」继续设置云端执行。</p>}
        <nav aria-label="会员分区">
          {(
            [
              ["overview", "会员概览"],
              ["plans", "套餐与权益"],
              ["orders", "订单与记录"],
              ["referral", "邀请有礼"],
            ] as const
          ).map(([id, label]) => (
            <button key={id} aria-pressed={tab === id} onClick={() => goTab(id)}>
              {label}
            </button>
          ))}
        </nav>
        {msg && (
          <p className="cloud-msg cloud-msg-success" role="status">
            {msg}
          </p>
        )}
        {error && (
          <p className="secondary-alert" role="alert">
            {error}
          </p>
        )}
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

        {tab === "overview" && (
          <MembershipOverview
            status={status}
            tier={effTier}
            plans={plans}
            expired={expiredHint}
            select={(tier) => {
              setPreferredTier(tier);
              goTab("plans");
            }}
            onLogs={onOpenLogs}
            details={
              <details className="membership-details">
                <summary>
                  权益详情
                  <span>来源、赠送、待生效区间与支持说明</span>
                </summary>
                <div className="membership-details-body">
                  {pendingPeriods.length > 0 && (
                    <p className="membership-source membership-pending-periods">
                      待生效区间：
                      {pendingPeriods
                        .map((p) => `${p.tier_name}（${fmtDate(p.starts_at)} 至 ${fmtDate(p.ends_at)}）`)
                        .join("；")}
                    </p>
                  )}
                  {source !== "free" && source !== "legacy" && (
                    <p className="membership-source">
                      来源：{sourceLabel(source)}
                      {source === "purchase" || source === "code" ? "（不延长首购资格）" : ""}
                    </p>
                  )}
                  {gift && gift.granted && (
                    <p className="membership-source membership-gift-source">
                      注册赠送：已赠送 {gift.months} 个月 {gift.tier_name} 会员（{gift.tier_subtitle}），有效期至{" "}
                      {fmtDate(gift.end_at)}
                      {giftLabel}；赠礼不自动扣款。
                    </p>
                  )}
                  {!status.membership_enabled && (
                    <p className="membership-source">会员功能灰度准备中；开关打开前，Free 仍按现有免费版额度执行。</p>
                  )}
                  <p className="membership-card-notes">
                    <BadgeCheck size={14} aria-hidden="true" />
                    <span>本地功能始终免费，不受会员影响</span>
                    {(ent.ai_daily_limit ?? 0) > 0 && (
                      <span className="membership-support">云端 AI：每日 {ent.ai_daily_limit} 次请求</span>
                    )}
                  </p>
                </div>
              </details>
            }
          >
            {suspended && (
              <div className="membership-expiring" role="status">
                <CircleAlert size={15} aria-hidden="true" />
                <span>
                  会员权益已被管理员暂停
                  {suspendNoteShown ? <span title={suspendNote}>：{suspendNoteShown}</span> : null}。
                  {status.suspended_until ? `剩余有效期保留至 ${fmtDate(status.suspended_until)}，恢复后继续生效；` : ""}
                  {status.trial ? "暂停期间云端托管按当前权益核定" : "暂停期间按 Free 档位执行"}
                  {downgrade && downgrade.paused_now > 0
                    ? `，其中 ${downgrade.paused_now} 个超限的云端任务已暂停（不删除）`
                    : ""}
                  ，如有疑问请联系管理员。
                </span>
              </div>
            )}
            {expiring && status.current_period_end && (
              <div className="membership-expiring" role="status">
                <CircleAlert size={15} aria-hidden="true" />
                <span>
                  {left === 0 ? "会员今天到期" : `会员 ${left} 天后到期`}（{fmtDate(status.current_period_end)}
                  ）。到期后回落到 {expiryTierLabel}：{expiryLine}；
                  {expiryWillPause == null
                    ? "尚未确认受影响的任务数，超出额度的任务到期后将暂停"
                    : expiryWillPause > 0 && downgrade?.expiry_limit_tasks === 0
                      ? `这 ${expiryWillPause} 个云端任务到期后都会暂停，可切回本地继续执行`
                    : expiryWillPause > 0
                      ? `你当前 ${downgrade?.cloud_tasks ?? usage.cloud_tasks} 个云端任务，将有 ${expiryWillPause} 个超出上限、到期后暂停（由你选择保留项，不静默删除）`
                      : "当前云端任务在额度内，到期不受影响"}
                  {expiryAffectedAccounts > 0
                    ? `；${expiryAccounts} 个云端账号中有 ${expiryAffectedAccounts} 个超出上限（不会删除，但到期后不能再新增）`
                    : ""}
                  。
                </span>
                <div className="membership-expiring-actions">
                  {renewPlan && renewCents != null && (
                    <button
                      className="btn btn-primary btn-sm"
                      type="button"
                      disabled={!status.membership_enabled || !!busyKey}
                      onClick={() => void buy(renewPlan, 1)}
                    >
                      {busyKey === "buy-" + effTier + "-1" ? "下单中…" : `续费 1 个月 ${yuan(renewCents)}`}
                    </button>
                  )}
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => goTab("plans")}>
                    比较其他套餐
                  </button>
                </div>
              </div>
            )}
            {expiredHint && !suspended && (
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
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => goTab("plans")}>
                    续费
                  </button>
                </div>
              </div>
            )}
            {downgrade && downgrade.limit_tasks > 0 && (downgrade.over_limit || downgrade.paused_now > 0) && (
              <DowngradeCard
                state={downgrade}
                keepIds={keepIds}
                busy={busyKey === "keep"}
                onToggle={toggleKeep}
                onSave={() => void saveKeep()}
                onPlans={() => goTab("plans")}
              />
            )}
          </MembershipOverview>
        )}
        {tab === "plans" && (
          <MembershipPlans
            key={effTier}
            plans={plans}
            status={status}
            currentTier={effTier}
            busyKey={busyKey}
            initialTier={preferredTier}
            onBuy={(p, months) => void buy(p, months)}
          />
        )}
        {tab === "orders" && (
          <div>
            <OrdersTable
              orders={orders}
              appeals={appeals}
              busyKey={busyKey}
              onReopen={(order) => setDialog({ kind: "pay", order })}
              onCancel={(orderNo) => void cancelOrder(orderNo)}
              onAppeal={(appeal) => setDialog({ kind: "appeal", appeal })}
              history={history}
            />
            <AppealsList appeals={appeals} onAppeal={(appeal) => setDialog({ kind: "appeal", appeal })} />
          </div>
        )}
        {tab === "referral" && <MembershipReferral key={accountEmail} notify={notify} refresh={referralRefresh} />}
      </div>

      {dialog?.kind === "pay" && (
        <PayDialog
          order={dialog.order}
          status={status}
          onDismiss={() => setDialog(null)}
          onCloseOrder={() => void cancelOrder(dialog.order.order_no, true)}
          onPaid={() => void orderPaid(dialog.order)}
          busy={busyKey === "cancel-" + dialog.order.order_no}
          onPaidChange={() => void loadStatus()}
          onOrderUpdate={(fresh) => {
            setOrders((list) => list.map((o) => (o.order_no === fresh.order_no ? fresh : o)));
          }}
          onExpired={(fresh) => {
            setOrders((list) => list.map((o) => (o.order_no === fresh.order_no ? fresh : o)));
            show("订单已过期，请重新下单；如已误付，可在订单中认领误付款");
          }}
          onAppeal={() => setDialog({ kind: "appeal", appeal: { kind: "not_credited", order: dialog.order } })}
        />
      )}
      {dialog?.kind === "redeem" && (
        <RedeemDialog
          onClose={() => setDialog(null)}
          onRedeemed={(preview) => {
            setDialog(null);
            show("兑换成功，会员权益已到账");
            void afterChange();
            if (!preview.already_redeemed) petEvent({ type: "result", ok: true, now: Date.now() });
            if (returnTaskName) onReturnTask?.();
          }}
        />
      )}
      {dialog?.kind === "appeal" && (
        <AppealDialog
          kind={dialog.appeal.kind}
          order={dialog.appeal.order}
          onClose={() => setDialog(null)}
          onSubmitted={async () => {
            setDialog(null);
            show(dialog.appeal.kind === "refund_request" ? "退款申请已提交，管理员核对后会通知你" : "已提交付款申诉，管理员会核对流水并通知你");
            await afterChange();
          }}
        />
      )}
      {dialog?.kind === "notices" && (
        <NoticesDialog
          notices={notices}
          compensations={compensations}
          history={history}
          onClose={() => setDialog(null)}
          onRead={markOneRead}
          onReadAll={() => void markAllRead()}
        />
      )}
    </>
  );
}

function DowngradeCard({
  state,
  keepIds,
  busy,
  onToggle,
  onSave,
  onPlans,
}: {
  state: MembershipDowngrade;
  keepIds: string[];
  busy: boolean;
  onToggle: (localId: string) => void;
  onSave: () => void;
  onPlans: () => void;
}) {
  const paused = state.tasks.filter((t) => t.paused);
  return (
    <section className="panel membership-downgrade" aria-label="到期降级与保留项">
      <div className="membership-usage-head">
        <div>
          <h2>到期后保留哪些云端任务？</h2>
          <p>
            当前 {state.tier_name} 的云端任务上限为 {state.limit_tasks} 个，你有 {state.cloud_tasks} 个云端任务。
            {state.paused_now > 0
              ? `其中 ${state.paused_now} 个已按规则暂停，不会静默删除；`
              : `超出上限的 ${state.will_pause} 个在到期后会暂停。`}
            勾选要保留的任务，其余保持暂停；续费后全部恢复，配置与凭据保留 30 天。
          </p>
        </div>
        <span className="tag tag-warn">已暂停 {state.paused_now} / 超出 {state.will_pause}</span>
      </div>
      <div className="membership-keep-list" role="group" aria-label="选择保留的云端任务">
        {state.tasks.map((t) => {
          const checked = keepIds.includes(t.local_id);
          return (
            <label key={t.local_id} data-paused={t.paused ? "1" : "0"}>
              <input
                type="checkbox"
                checked={checked}
                disabled={!checked && keepIds.length >= state.limit_tasks}
                onChange={() => onToggle(t.local_id)}
              />
              <span>
                {t.name}
                {t.device_name ? ` · ${t.device_name}` : ""}
                {t.paused ? " · 已暂停" : ""}
              </span>
            </label>
          );
        })}
      </div>
      <div className="cloud-access-actions">
        <button className="btn btn-ghost btn-sm" type="button" onClick={onPlans}>
          去续费 / 升级
        </button>
        <button className="btn btn-primary btn-sm" type="button" onClick={onSave} disabled={busy || keepIds.length > state.limit_tasks}>
          {busy ? "保存中…" : `保存保留项（已选 ${keepIds.length} / ${state.limit_tasks}）`}
        </button>
      </div>
      {paused.length > 0 && (
        <p className="membership-usage-warn" role="status">
          <Info size={14} aria-hidden="true" />
          超出的任务已暂停：暂停的云端任务仍占云端任务名额，切回本地或删除后释放；续费后全部自动恢复。
        </p>
      )}
    </section>
  );
}

function summaryLine(tasks: number, accounts: number, runs: number): string {
  return `${tasks} 个云端任务 / ${accounts} 个云端账号 / 每日 ${runs} 次`;
}

function OrdersTable({
  orders,
  appeals,
  busyKey,
  onReopen,
  onCancel,
  onAppeal,
  history,
}: {
  orders: BillingOrder[];
  appeals: BillingAppeal[];
  busyKey: string;
  onReopen: (order: BillingOrder) => void;
  onCancel: (orderNo: string) => void;
  onAppeal: (appeal: { kind: "refund_request" | "not_credited"; order?: BillingOrder }) => void;
  history: MembershipEvent[];
}) {
  const now = Date.now() / 1000;
  const pendingByOrder = new Map<string, BillingAppeal>();
  for (const a of appeals) {
    if (a.status === "pending" && a.order_no) pendingByOrder.set(a.order_no, a);
  }
  const [filter, setFilter] = useState("all");
  const list = orders.filter(
    (o) =>
      filter === "all" || (filter === "pending" ? orderPending(o, now) || o.status === "partial" : o.status === filter),
  );
  return (
    <section className="membership-orders ma-page" aria-label="订单记录">
      <div className="ma-title">
        <h2>我的订单</h2>
        <div className="ma-switch">
          {[
            ["all", "全部"],
            ["pending", "待支付"],
            ["paid", "已支付"],
          ].map(([key, label]) => (
            <button key={key} aria-pressed={filter === key} onClick={() => setFilter(key)}>
              {label}
            </button>
          ))}
        </div>
      </div>
      <div className="ma-box ma-list">
        {!list.length && <div className="ma-empty">暂无{filter === "all" ? "" : orderStatusLabel(filter)}订单</div>}
        {list.map((o) => {
          const pending = orderPending(o, now);
          const claimable = orderClaimable(o, now);
          const duplicateClaimable = orderDuplicateClaimable(o, now);
          const label = o.status === "pending" && !pending ? "已过期" : orderStatusLabel(o.status);
          const badge =
            o.status === "paid"
              ? "ok"
              : pending || o.status === "partial" || o.status === "closed_refund_due"
                ? "warn"
                : "";
          return (
            <details key={o.order_no}>
              <summary>
                <ReceiptText />
                <div>
                  <strong>
                    {tierName(o.tier)} {tierSub(o.tier)} · {monthsLabel(o.months)}
                  </strong>
                  {fmtDateTime(o.created_at)}
                </div>
                <strong>
                  {o.status === "partial" ? (
                    <>
                      已认领 {yuan(o.paid_cents ?? 0)} / 应付 {yuan(o.pay_cents)}
                    </>
                  ) : (
                    yuan(o.status === "paid" ? (o.paid_cents ?? o.pay_cents) : o.pay_cents)
                  )}
                </strong>
                <span className={"secondary-badge " + badge}>{label}</span>
                <ChevronDown />
              </summary>
              <div className="ma-extra">
                <span>
                  订单号 <code>{o.order_no}</code>
                  {o.price_kind === "first" ? " · 首购" : ""}
                </span>
                {(pending || (["partial", "expired", "cancelled", "pending"].includes(o.status) && claimable)) && (
                  <span className="membership-row-actions">
                    <button className="btn btn-ghost btn-sm" type="button" onClick={() => onReopen(o)}>
                      {o.status === "partial" ? "查看 / 补差" : pending ? "继续支付" : "认领误付款"}
                    </button>
                    {pending && (
                      <button
                        className="btn btn-ghost btn-sm"
                        type="button"
                        disabled={busyKey === "cancel-" + o.order_no}
                        onClick={() => onCancel(o.order_no)}
                      >
                        关闭
                      </button>
                    )}
                  </span>
                )}
                {o.status === "paid" && (
                  <span className="membership-row-actions">
                    {duplicateClaimable && (
                      <button className="btn btn-ghost btn-sm" type="button" onClick={() => onReopen(o)}>
                        重复付款处理
                      </button>
                    )}
                    {pendingByOrder.has(o.order_no) ? (
                      <span className="tag tag-warn">退款申请处理中</span>
                    ) : (
                      <button
                        className="btn btn-ghost btn-sm"
                        type="button"
                        onClick={() => onAppeal({ kind: "refund_request", order: o })}
                      >
                        申请退款
                      </button>
                    )}
                  </span>
                )}
                {o.status === "closed_refund_due" && <span className="muted">待退款 {yuan(o.paid_cents ?? 0)}</span>}
              </div>
            </details>
          );
        })}
      </div>
      <p className="membership-orders-note">
        7 天内未产生云端执行的已支付订单可申请人工退款。
        <button className="secondary-link" type="button" onClick={() => onAppeal({ kind: "not_credited" })}>
          已付款但未到账？
        </button>
      </p>
      <div className="ma-title">
        <h2>权益变动</h2>
        <span>购买、兑换、赠送与补偿</span>
      </div>
      <div className="ma-box ma-history">
        {!history.length && <div className="ma-empty">暂无权益变动</div>}
        {history.map((h) => (
          <div key={h.id}>
            <span>{fmtDate(h.created_at)}</span>
            <strong>
              {h.label}
              {h.tier_name ? " · " + h.tier_name : ""}
            </strong>
            <b>{h.days > 0 ? "+" + h.days + " 天" : "权益调整"}</b>
            <span>{h.new_end_at ? fmtDate(h.new_end_at) + " 到期" : "—"}</span>
          </div>
        ))}
      </div>
    </section>
  );
}

const APPEAL_KIND: Record<string, string> = { not_credited: "已付款但未到账", refund_request: "退款申请" };
const APPEAL_STATUS: Record<string, string> = { pending: "待处理", resolved: "已处理", rejected: "未通过" };

/** 我的申诉与退款申请记录（方案 §6.3 / §6.5）。 */

function AppealsList({
  appeals,
  onAppeal,
}: {
  appeals: BillingAppeal[];
  onAppeal: (appeal: { kind: "refund_request" | "not_credited"; order?: BillingOrder }) => void;
}) {
  if (appeals.length === 0) return null;
  return (
    <section className="panel cloud-list membership-appeals" aria-label="我的申诉">
      <div className="membership-usage-head">
        <div>
          <h2>我的申诉与退款申请</h2>
          <p>管理员核对流水或登记退款后会发站内通知；处理结果保留在这里。</p>
        </div>
        <button className="btn btn-ghost btn-sm" type="button" onClick={() => onAppeal({ kind: "not_credited" })}>
          已付款但未到账？
        </button>
      </div>
      <div className="membership-table-wrap">
        <table className="membership-table">
          <thead>
            <tr><th>类型</th><th>订单</th><th>说明</th><th>状态</th><th>提交时间</th><th>处理说明</th></tr>
          </thead>
          <tbody>
            {appeals.map((a) => (
              <tr key={a.id}>
                <td>{APPEAL_KIND[a.kind] ?? a.kind}{a.kind === "refund_request" && !a.eligible ? <span className="tag tag-warn">特批</span> : null}</td>
                <td><code>{a.order_no || "—"}</code></td>
                <td>{a.reason || "—"}{a.trade_no ? <small className="muted"> 交易号 {a.trade_no}</small> : null}</td>
                <td>
                  <span className={"secondary-badge " + (a.status === "resolved" ? "ok" : a.status === "pending" ? "warn" : "")}>
                    {APPEAL_STATUS[a.status] ?? a.status}
                  </span>
                </td>
                <td>{fmtDateTime(a.created_at)}</td>
                <td>{a.admin_note || "—"}{a.refund_no ? <small className="muted"> 退款单 {a.refund_no}</small> : null}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

/** 提交申诉：退款申请带订单与资格预检；未到账申诉可填交易号/付款时间。 */
function AppealDialog({
  kind,
  order,
  onClose,
  onSubmitted,
}: {
  kind: "refund_request" | "not_credited";
  order?: BillingOrder;
  onClose: () => void;
  onSubmitted: () => void | Promise<void>;
}) {
  const [tradeNo, setTradeNo] = useState("");
  const [paidAt, setPaidAt] = useState("");
  const [reason, setReason] = useState("");
  const [eligibility, setEligibility] = useState<{ eligible: boolean; reason: string } | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (kind !== "refund_request" || !order) return;
    let alive = true;
    api
      .checkRefundEligibility(order.order_no)
      .then((r) => { if (alive) setEligibility(r); })
      .catch(() => { if (alive) setEligibility(null); });
    return () => { alive = false; };
  }, [kind, order]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (busy) return;
    setError("");
    if (kind === "not_credited" && !tradeNo.trim() && !paidAt.trim() && !order) {
      setError("请填写支付宝交易号或付款时间，方便管理员核对流水");
      return;
    }
    if (kind === "refund_request" && !order) {
      setError("请从订单记录里选择要申请退款的订单");
      return;
    }
    setBusy(true);
    try {
      await api.submitBillingAppeal({
        kind,
        orderNo: order?.order_no ?? "",
        tradeNo: tradeNo.trim(),
        paidAt: paidAt.trim(),
        reason: reason.trim(),
      });
      await onSubmitted();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <BaseDialog className="location-dialog confirm-dialog membership-appeal-dialog" aria-label={APPEAL_KIND[kind]} onDismiss={onClose} blocked={busy}>
      <div className="panel cloud-login-card">
        <h2>{APPEAL_KIND[kind]}</h2>
        {kind === "refund_request" && order ? (
          <p>
            订单 <code>{order.order_no}</code>（{order.tier_name} · {monthsLabel(order.months)}，实付 {yuan(order.pay_cents)}）。
            购买后 7 天内且未产生云端执行可全额退款；不符合条件的申请会转人工特批。
          </p>
        ) : (
          <p>如果已用支付宝付款但会员还没到账，请填写交易号或付款时间，管理员核对流水后会补单或通知你。</p>
        )}
        {kind === "refund_request" && eligibility && (
          <p className={"membership-appeal-eligibility" + (eligibility.eligible ? " is-ok" : " is-warn")} role="status">
            {eligibility.reason}
          </p>
        )}
        <form onSubmit={(e) => void submit(e)}>
          {order && (
            <label className="cloud-login-field">
              <span>订单号</span>
              <input value={order.order_no} readOnly />
            </label>
          )}
          {kind === "not_credited" && (
            <>
              <label className="cloud-login-field">
                <span>支付宝交易号</span>
                <input value={tradeNo} onChange={(e) => setTradeNo(e.target.value)} placeholder="账单详情里的交易号" maxLength={64} />
              </label>
              <label className="cloud-login-field">
                <span>付款时间</span>
                <input value={paidAt} onChange={(e) => setPaidAt(e.target.value)} placeholder="如 2026-12-20 10:05" maxLength={32} />
              </label>
            </>
          )}
          <label className="cloud-login-field">
            <span>说明（可空）</span>
            <textarea value={reason} onChange={(e) => setReason(e.target.value)} rows={3} maxLength={500} placeholder="补充情况，方便管理员核对" />
          </label>
          {error && <p className="secondary-alert" role="alert">{error}</p>}
          <div className="cloud-access-actions">
            <button className="btn btn-ghost" type="button" onClick={onClose} disabled={busy}>取消</button>
            <button className="btn btn-primary" type="submit" disabled={busy}>
              {busy ? "提交中…" : kind === "refund_request" ? "提交退款申请" : "提交申诉"}
            </button>
          </div>
        </form>
      </div>
    </BaseDialog>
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
  onOrderUpdate,
  onExpired,
  onAppeal,
}: {
  order: BillingOrder;
  status: MembershipStatus;
  busy: boolean;
  onDismiss: () => void;
  onCloseOrder: () => void;
  onPaid: () => void;
  onPaidChange: () => void;
  onOrderUpdate: (fresh: BillingOrder) => void;
  onExpired: (fresh: BillingOrder) => void;
  onAppeal: () => void;
}) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  const [copied, setCopied] = useState(false);
  const [waited, setWaited] = useState(0);
  const [checking, setChecking] = useState(false);
  const [pollError, setPollError] = useState("");
  const [fresh, setFresh] = useState<BillingOrder>(order);
  const [claimOpen, setClaimOpen] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [scanError, setScanError] = useState("");
  const [candidates, setCandidates] = useState<ClaimCandidate[]>([]);
  const [pickedId, setPickedId] = useState<number | null>(null);
  const [tradeInput, setTradeInput] = useState("");
  const [claiming, setClaiming] = useState(false);
  const [duplicating, setDuplicating] = useState<"" | "renew" | "refund">("");
  const [claimError, setClaimError] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [notice, setNotice] = useState("");
  const [qrZoom, setQrZoom] = useState(false);
  const done = useRef(false);
  const expiredHandled = useRef(false);
  // 父组件每次重渲染都会传新的内联回调；放进 ref 里，轮询定时器只跟订单号绑定，
  // 不会因为父组件 state 变化被反复清理重启（否则到账确认会被推迟、等待计数会跳变）
  const paidRef = useRef(onPaid);
  const expiredRef = useRef(onExpired);
  const updateRef = useRef(onOrderUpdate);
  paidRef.current = onPaid;
  expiredRef.current = onExpired;
  updateRef.current = onOrderUpdate;

  // 每秒刷新剩余时间
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => window.clearInterval(t);
  }, []);

  const remaining = fresh.status === "pending" ? Math.max(0, fresh.expires_at - now) : 0;
  const topupRemaining =
    fresh.status === "partial" ? Math.max(0, (fresh.topup_expires_at ?? 0) - now) : 0;
  const claimWindowEnd = fresh.claim_window_ends_at ?? fresh.expires_at + 7 * 86_400;
  const claimWindowLeft = Math.max(0, claimWindowEnd - now);
  const claimable = orderClaimable(fresh, now);
  const duplicateClaimable = orderDuplicateClaimable(fresh, now);
  const timedOut = fresh.status === "pending" && remaining <= 0;
  const partialQuoteExpired = fresh.status === "partial" && topupRemaining <= 0;
  const partialDeadlineOver =
    fresh.status === "partial" && fresh.partial_deadline != null && fresh.partial_deadline <= now;
  const partialDeadlineLeft =
    fresh.status === "partial"
      ? fresh.partial_deadline != null
        ? Math.max(0, fresh.partial_deadline - now)
        : Math.max(0, fresh.partial_remaining_seconds ?? 0)
      : 0;
  const payable = fresh.status === "pending" || (fresh.status === "partial" && !partialDeadlineOver);
  const canClose = fresh.status === "pending" && remaining > 0;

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
        updateRef.current(next);
        if (next.status === "paid") {
          done.current = true;
          paidRef.current();
        } else if (
          ["expired", "cancelled", "refunded", "closed_refund_due"].includes(next.status) &&
          !expiredHandled.current
        ) {
          expiredHandled.current = true;
          expiredRef.current(next);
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
  }, [order.order_no]);

  // 兜底：本地倒计时归零后立刻查一次，服务端已过期就关闭提示
  useEffect(() => {
    if (!timedOut || done.current || expiredHandled.current || fresh.status !== "pending") return;
    api
      .getMembershipOrder(order.order_no)
      .then((next) => {
        if (next.status === "paid") {
          done.current = true;
          paidRef.current();
        } else if (["expired", "cancelled", "closed_refund_due"].includes(next.status)) {
          expiredHandled.current = true;
          expiredRef.current(next);
        }
      })
      .catch(() => {});
  }, [timedOut, fresh.status, order.order_no]);

  async function checkNow() {
    if (checking || done.current) return;
    setChecking(true);
    try {
      const next = await api.getMembershipOrder(order.order_no);
      setFresh(next);
      updateRef.current(next);
      setPollError("");
      setWaited(0);
      if (next.status === "paid") {
        done.current = true;
        onPaid();
      } else if (["expired", "cancelled", "closed_refund_due"].includes(next.status)) {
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

  async function runScan() {
    if (scanning) return;
    setScanning(true);
    setScanError("");
    setClaimError("");
    try {
      const r = await api.scanMembershipOrderClaims(order.order_no);
      const list = r.candidates ?? [];
      setCandidates(list);
      setPickedId(list.length === 1 ? list[0].candidate_id : null);
      setTradeInput("");
    } catch (e) {
      setScanError(String(e));
      setCandidates([]);
      setPickedId(null);
      setTradeInput("");
    } finally {
      setScanning(false);
    }
  }

  async function confirmClaim() {
    const credential = tradeInput.trim();
    if (claiming || pickedId == null || credential.length < 8) return;
    setClaiming(true);
    setClaimError("");
    try {
      const next = await api.claimMembershipOrderPayment(order.order_no, pickedId, credential);
      setFresh(next);
      updateRef.current(next);
      setWaited(0);
      if (next.status === "paid") {
        done.current = true;
        onPaid();
        return;
      }
      setClaimOpen(false);
      setNotice(`已认领 ${yuan(next.paid_cents ?? 0)}，还需补差 ${yuan(next.topup_cents ?? 0)}`);
    } catch (e) {
      setClaimError(String(e));
    } finally {
      setClaiming(false);
    }
  }

  async function confirmDuplicate(action: "renew" | "refund") {
    const credential = tradeInput.trim();
    if (duplicating || pickedId == null || credential.length < 8) return;
    setDuplicating(action);
    setClaimError("");
    try {
      const next = await api.claimMembershipOrderDuplicate(order.order_no, pickedId, credential, action);
      setFresh(next);
      updateRef.current(next);
      setClaimOpen(false);
      if (action === "renew") {
        onPaid();
      } else {
        setNotice("已登记重复付款退款申请，管理员核对后会线下打款到原支付宝");
      }
    } catch (e) {
      setClaimError(String(e));
    } finally {
      setDuplicating("");
    }
  }

  async function refreshQuote() {
    if (refreshing) return;
    setRefreshing(true);
    setClaimError("");
    try {
      const next = await api.refreshMembershipTopup(order.order_no);
      setFresh(next);
      updateRef.current(next);
      setWaited(0);
      setNotice(`已刷新补差金额：${yuan(next.topup_cents ?? 0)}`);
    } catch (e) {
      setClaimError(String(e));
    } finally {
      setRefreshing(false);
    }
  }

  async function copy() {
    const cents = fresh.status === "partial" ? (fresh.topup_cents ?? 0) : fresh.pay_cents;
    const text = (cents / 100).toFixed(2);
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
  const isPartial = fresh.status === "partial";
  const isPaid = fresh.status === "paid";
  const amountCents = isPartial ? (fresh.topup_cents ?? 0) : fresh.pay_cents;
  const paidCents = fresh.paid_cents ?? 0;
  const remainingCents = fresh.remaining_cents ?? Math.max(0, fresh.pay_cents - paidCents);
  const topupDiff = Math.max(0, (fresh.topup_cents ?? 0) - remainingCents);
  const windowOver = claimWindowLeft <= 0;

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
              <>
                <button
                  type="button"
                  className="membership-qr-btn"
                  aria-label="放大收款码"
                  title="点击放大收款码"
                  onClick={() => setQrZoom(true)}
                >
                  <img src={qr} alt="支付宝收款码" width={188} height={188} style={{ borderRadius: 8 }} />
                </button>
                <span className="membership-qr-hint">点击放大 · 手机端可长按保存</span>
              </>
            ) : (
              <div className="membership-qr-missing" role="note">
                <Info size={18} aria-hidden="true" />
                <span>云端尚未配置收款码图片。请按下方金额向管理员提供的支付宝收款码付款，并保留交易号。</span>
              </div>
            )}
          </div>
          <div className="membership-pay-info">
            <div className="membership-amount">
              <span>{isPartial ? "还需补差" : "本单应付"}</span>
              <strong>{yuan(amountCents)}</strong>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copy()}>
                {copied ? <Check size={14} /> : <Copy size={14} />}{copied ? "已复制金额" : isPartial ? "复制补差金额" : "复制金额"}
              </button>
            </div>
            {isPartial && (
              <p className="membership-pay-claimed">
                已认领 <strong>{yuan(paidCents)}</strong> · 订单应付 {yuan(fresh.pay_cents)} · 还需补差 {yuan(remainingCents)}（另含识别尾差 {yuan(topupDiff)}）
              </p>
            )}
            <p className="membership-pay-warn">
              <CircleAlert size={15} aria-hidden="true" />
              {isPartial
                ? "已认领的误付款已登记，请按上方补差金额付款。末尾几分钱是本次补差的唯一标识；补差金额 24 小时内有效，过期请刷新，超过补差截止时间会自动关闭并登记退款。补差付款账号需与原认领流水一致才会自动开通。"
                : "必须按显示金额付款。末尾几分钱是本订单的唯一标识，多付、少付或扫旧码不会自动开通；金额付错或多付不超过 0.99 元，可在下方认领误付款。"}
            </p>
            {(claimable || duplicateClaimable) && (
              <button
                className="secondary-link membership-claim-entry"
                type="button"
                onClick={() => {
                  setClaimOpen(true);
                  void runScan();
                }}
              >
                {isPaid
                  ? "重复付款了？转续费 / 申请退款"
                  : isPartial
                    ? "再认领一笔误付流水"
                    : "金额付错了？认领误付款"}
              </button>
            )}
            {claimOpen && (
              <div className="membership-claim-panel">
                <div className="membership-claim-head">
                  <strong>{isPaid ? "处理重复付款" : "认领误付流水"}</strong>
                  <span>
                    {isPaid
                      ? "仅显示订单到账后 7 天内未匹配、与本单金额相差不超过 0.99 元的付款；转续费按同档常规价开通，首购特价单只能申请退款"
                      : "仅显示订单有效期内未匹配的付款；认领金额不超过剩余应付 + 0.99 元；须填写支付宝账单里的交易号（完整或后 8 位）"}
                  </span>
                </div>
                {scanning ? (
                  <p className="membership-claim-empty"><RefreshCw size={14} className="membership-spin" /> 正在扫描可认领流水…</p>
                ) : scanError ? (
                  <p className="is-error" role="alert">{scanError}</p>
                ) : candidates.length === 0 ? (
                  <p className="membership-claim-empty">
                    {isPaid
                      ? "没有找到重复付款流水。如确认重复付款，可提交申诉由管理员核对。"
                      : "没有找到可认领的流水。确认已用本人支付宝付款后，可提交申诉由管理员核对。"}
                  </p>
                ) : (
                  <ul className="membership-claim-list">
                    {candidates.map((c) => (
                      <li key={c.candidate_id}>
                        <label>
                          <input
                            type="radio"
                            name="claim-candidate"
                            checked={pickedId === c.candidate_id}
                            onChange={() => setPickedId(c.candidate_id)}
                          />
                          <span>
                            <strong>{yuan(c.amount_cents)}</strong> · {fmtDateTime(c.paid_at)}
                            {c.other_account_masked ? ` · 付款账号 ${c.other_account_masked}` : ""}
                          </span>
                        </label>
                      </li>
                    ))}
                  </ul>
                )}
                {candidates.length > 0 && (
                  <label className="membership-claim-credential">
                    <span>支付宝交易号（完整交易号或后 8 位）</span>
                    <input
                      value={tradeInput}
                      onChange={(e) => setTradeInput(e.target.value)}
                      placeholder="如 20261221220014… 或后 8 位"
                      autoComplete="off"
                      aria-label="支付宝交易号或后 8 位"
                    />
                    <small className="muted">请打开支付宝账单复制交易号；只填完整交易号或后 8 位，用于防止误认领他人付款。</small>
                  </label>
                )}
                {claimError && <p className="is-error" role="alert">{claimError}</p>}
                <div className="cloud-access-actions">
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => void runScan()} disabled={scanning || !!duplicating || claiming}>重新扫描</button>
                  {isPaid ? (
                    <>
                      <button
                        className="btn btn-primary btn-sm"
                        type="button"
                        onClick={() => void confirmDuplicate("renew")}
                        disabled={pickedId == null || tradeInput.trim().length < 8 || !!duplicating || claiming}
                      >
                        {duplicating === "renew" ? "处理中…" : "转为续费"}
                      </button>
                      <button
                        className="btn btn-ghost btn-sm"
                        type="button"
                        onClick={() => void confirmDuplicate("refund")}
                        disabled={pickedId == null || tradeInput.trim().length < 8 || !!duplicating || claiming}
                      >
                        {duplicating === "refund" ? "提交中…" : "申请退款"}
                      </button>
                    </>
                  ) : (
                    <button
                      className="btn btn-primary btn-sm"
                      type="button"
                      onClick={() => void confirmClaim()}
                      disabled={pickedId == null || tradeInput.trim().length < 8 || claiming || !!duplicating}
                    >
                      {claiming ? "认领中…" : "确认认领这笔付款"}
                    </button>
                  )}
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => setClaimOpen(false)}>收起</button>
                </div>
              </div>
            )}
            {notice && <p className="membership-claim-note" role="status">{notice}</p>}
            <dl>
              <div><dt>套餐</dt><dd>{fresh.tier_name}（{fresh.tier_subtitle}）</dd></div>
              <div><dt>时长</dt><dd>{monthsLabel(fresh.months)}</dd></div>
              <div><dt>牌价</dt><dd>{fresh.price_kind === "first" ? `首购 ${yuan(fresh.list_price_cents)}` : yuan(fresh.list_price_cents)}</dd></div>
              {isPartial ? (
                <>
                  <div><dt>已认领</dt><dd>{yuan(paidCents)}</dd></div>
                  <div><dt>还需补差</dt><dd>{yuan(remainingCents)}</dd></div>
                  <div><dt>补差含识别尾差</dt><dd>+{yuan(topupDiff)}（用于唯一匹配到账）</dd></div>
                </>
              ) : (
                <div><dt>含识别尾差</dt><dd>+{yuan(Math.max(0, diff))}（用于唯一匹配到账）</dd></div>
              )}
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
            {fresh.status === "paid" ? (
              <><Check size={15} aria-hidden="true" /><span>支付成功，会员权益已到账{duplicateClaimable ? "；如重复付款可在下方处理" : ""}</span></>
            ) : isPartial ? (
              partialDeadlineOver ? (
                <><CircleAlert size={15} aria-hidden="true" /><span>已超过补差截止时间，订单将自动关闭并登记退款；如有疑问请提交申诉</span></>
              ) : partialQuoteExpired ? (
                <><CircleAlert size={15} aria-hidden="true" /><span>{windowOver ? "补差已超过认领时限，请提交申诉" : "补差金额已过期，请刷新后按新金额付款"}</span></>
              ) : (
                <><RefreshCw size={15} aria-hidden="true" className="membership-spin" /><span>已认领 {yuan(paidCents)}，还需补差 {yuan(amountCents)}；付款后自动开通</span></>
              )
            ) : fresh.status === "closed_refund_due" ? (
              <><CircleAlert size={15} aria-hidden="true" /><span>部分付款已超时关闭，已登记待退款（{yuan(paidCents)}），管理员核对后会线下打款到原支付宝</span></>
            ) : timedOut || ["expired", "cancelled", "refunded"].includes(fresh.status) ? (
              <><CircleAlert size={15} aria-hidden="true" /><span>{claimable ? "订单已过期，如已误付可认领误付款" : "订单已过期，请重新下单或提交申诉"}</span></>
            ) : waited < 3 ? (
              <><Clock3 size={15} aria-hidden="true" /><span>正在确认付款… 请用支付宝扫码支付，付款后自动到账 {yuan(fresh.pay_cents)}，窗口保持打开即可</span></>
            ) : (
              <><RefreshCw size={15} aria-hidden="true" className="membership-spin" /><span>正在确认付款… 已等待 {waited} 秒，通常 1–2 分钟自动到账，无需重复确认；订单 10 分钟内有效，超时请勿重复支付</span></>
            )}
          </div>
          <span className="membership-pay-timer">
            {isPartial
              ? partialDeadlineOver
                ? "已过补差截止"
                : partialDeadlineLeft > 0
                  ? `补差截止剩余 ${clock(partialDeadlineLeft)}`
                  : topupRemaining > 0
                    ? `补差剩余 ${clock(topupRemaining)}`
                    : "补差金额已过期"
              : fresh.status === "pending" && remaining > 0 ? `订单剩余 ${clock(remaining)}`
              : fresh.status === "paid" ? "已支付"
              : fresh.status === "closed_refund_due" ? "待退款"
              : "订单已过期"}
          </span>
        </div>
        <footer className="membership-pay-foot">
          <p>
            {isPartial
              ? `已认领 ${yuan(paidCents)} 会保留在订单明细；补差到账后自动开通，超过补差截止时间未补齐会自动关闭并登记退款，也可提交申诉由管理员核对。`
              : fresh.status === "closed_refund_due"
                ? "订单已关闭等待退款；退款完成后状态会更新为已退款。"
                : "已付款但没到账？提供支付宝交易号或付款时间，由管理员人工核对。"}
            {pollError && <span className="is-error"> · 查询失败：{pollError}</span>}
          </p>
          <div className="cloud-access-actions">
            {partialQuoteExpired && !windowOver && !partialDeadlineOver && (
              <button className="btn btn-primary" type="button" onClick={() => void refreshQuote()} disabled={refreshing}>
                {refreshing ? "刷新中…" : "刷新补差金额"}
              </button>
            )}
            <button className="btn btn-ghost" type="button" onClick={onCloseOrder} disabled={busy || !canClose}>
              {busy ? "关闭中…" : "关闭订单"}
            </button>
            <button
              className="btn btn-ghost"
              type="button"
              onClick={() => void checkNow()}
              disabled={checking || !payable || timedOut || partialQuoteExpired || windowOver || partialDeadlineOver}
            >
              {checking ? "查询中…" : "我已完成付款"}
            </button>
            <button className="btn btn-ghost" type="button" onClick={onAppeal}>
              已付款未到账
            </button>
          </div>
        </footer>
        {qr && qrZoom && (
          <div className="membership-qr-zoom" role="region" aria-label="收款码大图">
            <img src={qr} alt="支付宝收款码大图" width={300} height={300} />
            <p>用支付宝扫一扫；手机端可长按或右键保存图片后再扫。</p>
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => setQrZoom(false)}>
              关闭大图
            </button>
          </div>
        )}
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
              <div>
                <span>开始生效</span>
                <strong>
                  {preview.start_at && preview.start_at * 1000 > Date.now()
                    ? `${fmtDateTime(preview.start_at)}（排队待生效）`
                    : "确认后立即生效"}
                </strong>
              </div>
              <div><span>新的到期</span><strong>{fmtDateTime(preview.new_period_end)}</strong></div>
            </div>
            {preview.pending_periods && preview.pending_periods.length > 0 && (
              <p className="membership-pending-periods">
                待生效区间：
                {preview.pending_periods
                  .map((p) => `${p.tier_name} ${fmtDateTime(p.starts_at)} 至 ${fmtDateTime(p.ends_at)}`)
                  .join("；")}
                （当前套餐到期前保持现有权益不变）
              </p>
            )}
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
  compensations,
  history,
  onClose,
  onRead,
  onReadAll,
}: {
  notices: MembershipNotice[];
  compensations: MyCompensation[];
  history: MembershipEvent[];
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
        <h3>补偿记录</h3>
        {compensations.length === 0 ? (
          <p className="cloud-center-empty">还没有收到故障补偿。</p>
        ) : (
          <ul className="membership-notice-list membership-compensation-list">
            {compensations.map((c) => (
              <li key={c.batch_key}>
                <div>
                  <strong>{c.incident_title || "服务故障补偿"} · {durationLabel(c.months, c.days)} {c.tier_name}</strong>
                  <span>{c.notified_at > 0 ? fmtDateTime(c.notified_at) : ""}</span>
                </div>
                <p>
                  补偿时长已接续到当前会员有效期，到期时间 {fmtDate(c.ends_at)}；到期后按 Free 执行，不自动续费。
                </p>
              </li>
            ))}
          </ul>
        )}
        <h3>有效期变化明细</h3>
        {history.length === 0 ? (
          <p className="cloud-center-empty">还没有有效期变化记录。</p>
        ) : (
          <ul className="membership-notice-list membership-history-list">
            {history.map((h) => (
              <li key={h.id}>
                <div>
                  <strong>{h.label}{h.tier_name ? ` · ${h.tier_name}` : ""}</strong>
                  <span>{fmtDateTime(h.created_at)}</span>
                </div>
                <p>
                  {h.days > 0 ? `增加 ${h.days} 天` : "权益调整"}
                  {h.old_end_at != null ? `；原到期 ${fmtDate(h.old_end_at)}` : ""}
                  {h.new_end_at != null ? `；新到期 ${fmtDate(h.new_end_at)}` : ""}
                </p>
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
