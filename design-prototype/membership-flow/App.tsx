import { useEffect, useMemo, useRef, useState } from "react";
import {
  BadgeCheck,
  Bell,
  CalendarClock,
  Check,
  CircleAlert,
  Clock3,
  Cloud,
  Copy,
  Crown,
  FileText,
  Gauge,
  History,
  Info,
  LogOut,
  Minus,
  Moon,
  RefreshCw,
  RotateCcw,
  Settings2,
  Square,
  Sun,
  Ticket,
  UsersRound,
  Wallet,
  X,
} from "lucide-react";
import logo from "../../public/timerbox.svg?raw";
import "../../src/tokens.css";
import "../../src/App.css";
import "../../src/App/views/secondary.css";
import "./membership.css";
import {
  addMonths,
  daysLeft,
  fmtDate,
  fmtDateTime,
  monthsLabel,
  orderNo,
  PERIODS,
  periodOf,
  periodPrice,
  planOf,
  PLANS,
  randomHex,
  tierRank,
  yuan,
  type Plan,
  type Tier,
} from "./data";

/** 真实 App 的视图：云端是顶栏右侧入口，主视图元里只有这 4 个。 */
type View = "plan" | "accounts" | "logs" | "settings" | "cloud";
type Section = "overview" | "tasks" | "devices" | "runs" | "jobs" | "admin";
type AdminSection = "overview" | "users" | "platform" | "audit" | "membership" | "orders" | "codes";

const MENU: { id: View; label: string }[] = [
  { id: "plan", label: "计划" },
  { id: "accounts", label: "账号" },
  { id: "logs", label: "执行日志" },
  { id: "settings", label: "设置" },
];

const CLOUD_SECTIONS: { id: Section; label: string }[] = [
  { id: "overview", label: "概览" },
  { id: "tasks", label: "任务" },
  { id: "devices", label: "设备" },
  { id: "runs", label: "执行记录" },
  { id: "jobs", label: "云端作业" },
];

const ADMIN_SECTIONS: { id: AdminSection; label: string; icon: typeof Gauge }[] = [
  { id: "overview", label: "运营概览", icon: Gauge },
  { id: "users", label: "用户与邀请", icon: UsersRound },
  { id: "platform", label: "平台设置", icon: Settings2 },
  { id: "audit", label: "安全审计", icon: History },
  { id: "membership", label: "会员管理", icon: Crown },
  { id: "orders", label: "订单与对账", icon: Wallet },
  { id: "codes", label: "兑换码与赠送", icon: Ticket },
];

interface OrderRow {
  order_no: string;
  tier: Tier;
  months: number;
  list: number;
  pay: number;
  kind: "first" | "regular";
  status: "pending" | "paid" | "cancelled" | "expired" | "refunded";
  created_at: number;
  expires_at: number;
  paid_at: number | null;
}

interface NoticeRow {
  id: number;
  title: string;
  body: string;
  time: number;
  unread: boolean;
}

interface DemoState {
  tier: Tier;
  /** 有效订阅到期时间（毫秒） */
  expiry: number | null;
  /** 无有效订阅时显示的「当前套餐」仍取 tier；expiry=null + tier=free 即免费用户 */
  tasks: number;
  accounts: number;
  devices: number;
  runsToday: number;
  firstUsed: boolean;
  orders: OrderRow[];
  notices: NoticeRow[];
  /** 当前待支付订单：用于演示 2–3 秒轮询与「正在确认付款」中间态 */
  pendingPay: { order: OrderRow; autoPayAt: number } | null;
  dismissedNotice: boolean;
  /** 演示默认值：老用户上线首发赠送（Plus）。新注册用户为 Starter。 */
  source: "launch" | "register" | "purchase" | "code" | "none";
  /** 因 Free 上限被暂停、等待用户选择保留项的云端任务数 */
  paused: number;
}


function now() {
  return Date.now();
}

/** 让演示中的到期时间落在一个月后，避免写死日期过时 */
function monthLater(): number {
  return addMonths(now(), 1);
}

type Scenario = "launchGift" | "expiring" | "expired" | "registerGift" | "free";

const SCENARIOS: { id: Scenario; label: string; hint: string }[] = [
  { id: "launchGift", label: "老用户首发赠送", hint: "Plus · 还有 31 天" },
  { id: "expiring", label: "到期前 7 天内", hint: "Plus · 还有 3 天" },
  { id: "expired", label: "已到期回落 Free", hint: "Free · 已暂停 3 个云端任务" },
  { id: "registerGift", label: "新注册赠送", hint: "Starter · 还有 30 天" },
  { id: "free", label: "Free 免费用户", hint: "未获赠 · 1 个云端任务" },
];

function scenarioState(kind: Scenario): DemoState {
  const base = initial();
  if (kind === "launchGift") return base;
  if (kind === "expiring") {
    const expiry = now() + 3 * 86_400_000;
    return {
      ...base,
      expiry,
      notices: [
        {
          id: 1,
          title: `${planOf(base.tier).name} 会员 ${daysLeft(expiry)} 天后到期`,
          body: `到期后回落到 Free：1 个云端任务 / 3 个账号 / 30 次每日执行。你当前有 4 个云端任务，超出部分会暂停并由你选择保留项。续费可保持现有额度，到期不自动扣款。`,
          time: now() - 3600_000,
          unread: false,
        },
      ],
    };
  }
  if (kind === "expired") {
    return {
      ...base,
      tier: "free",
      expiry: null,
      tasks: 1,
      accounts: 3,
      runsToday: 12,
      source: "none",
      paused: 3,
      notices: [
        {
          id: 1,
          title: `${planOf(base.tier).name} 已到期，已回落到 Free`,
          body: `你原有 4 个云端任务，Free 只保留 1 个：「午后步数同步」继续执行，其余 3 个已暂停。配置与凭据保留 30 天，续费即可恢复；到期未自动扣款。`,
          time: now() - 2 * 3600_000,
          unread: true,
        },
      ],
    };
  }
  if (kind === "registerGift") {
    return {
      ...base,
      tier: "starter",
      expiry: addMonths(now(), 1),
      tasks: 3,
      accounts: 5,
      runsToday: 66,
      source: "register",
      notices: [
        {
          id: 1,
          title: "已赠送 1 个月 Starter（轻享版）",
          body: `新用户注册福利：有效期至 ${fmtDate(addMonths(now(), 1))}，到期后按 Free 执行，不自动扣款。`,
          time: now() - 600_000,
          unread: true,
        },
      ],
    };
  }
  return {
    ...base,
    tier: "free",
    expiry: null,
    tasks: 1,
    accounts: 2,
    runsToday: 8,
    source: "none",
    notices: [],
  };
}

function initial(): DemoState {
  const expiry = monthLater();
  return {
    tier: "plus",
    expiry,
    tasks: 4,
    accounts: 6,
    devices: 1,
    runsToday: 166,
    firstUsed: false,
    orders: [],
    notices: [
      {
        id: 1,
        title: "已为你开通 1 个月 Plus（个人版）",
        body: `上线首发福利：免费版从 10 个云端托管任务收紧为 1 个，老用户自动获赠 1 个月 Plus 作为过渡。有效期至 ${fmtDate(expiry)}，到期后按 Free 执行，不自动扣款。`,
        time: now() - 2 * 3600_000,
        unread: true,
      },
    ],
    pendingPay: null,
    dismissedNotice: false,
    source: "launch",
    paused: 0,
  };
}

const TIER_LABEL: Record<Tier, string> = {
  free: "Free",
  starter: "Starter",
  plus: "Plus",
  pro: "Pro",
  max: "Max",
};

function tierSub(tier: Tier) {
  return { free: "免费版", starter: "轻享版", plus: "个人版", pro: "畅享版", max: "专业版" }[tier];
}

/** 历史档（legacy_pro / legacy_invite）不在五档里，管理端列表要显示可读名字 */
function tierLabel(tier: string) {
  const labels: Record<string, string> = {
    free: "Free", starter: "Starter", plus: "Plus", pro: "Pro", max: "Max",
    legacy_pro: "Legacy Pro", legacy_invite: "Legacy Invite",
  };
  return labels[tier] ?? tier;
}

export default function App() {
  const [view, setView] = useState<View>("cloud");
  const [section, setSection] = useState<Section>("overview");
  const [adminSection, setAdminSection] = useState<AdminSection>("overview");
  const [mode, setMode] = useState<"light" | "dark">("light");
  const [state, setState] = useState<DemoState>(() => scenarioState("launchGift"));
  const [scenario, setScenario] = useState<Scenario>("launchGift");
  const [toast, setToast] = useState<{ text: string; tone?: "error" } | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);
  const [dialog, setDialog] = useState<null | { kind: "pay" } | { kind: "redeem" } | { kind: "notices" } | { kind: "downgrade" }>(null);
  /** 会员中心弹框：唯一的会员操作界面；云端中心概览只留只读摘要卡 */
  const [memberTab, setMemberTab] = useState<null | "overview" | "plans" | "orders" | "referral">(null);

  useEffect(() => {
    document.documentElement.dataset.theme = mode;
  }, [mode]);

  useEffect(() => () => clearTimeout(toastTimer.current), []);

  function notify(text: string, tone?: "error") {
    setToast({ text, tone });
    clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 4200);
  }

  function applyScenario(kind: Scenario) {
    setScenario(kind);
    setState(scenarioState(kind));
    setSection("overview");
    setMemberTab(null);
    setDialog(null);
  }

  function resetDemo() {
    applyScenario("launchGift");
    notify("已恢复初始演示数据");
  }

  /** 到期 / 订阅变化后同步任务数：演示里让到期降级有可感知的结果 */
  const stateRef = useRef(state);
  stateRef.current = state;

  const limits = useMemo(() => {
    const p = planOf(state.tier);
    return { tasks: p.tasks, accounts: p.accounts, devices: p.devices, runs: p.runs };
  }, [state.tier]);

  /** 真实轮询：待支付订单生成后 2.6 秒自动「到账」，展示 paid 后的权益变化 */
  useEffect(() => {
    if (!state.pendingPay) return;
    const t = window.setInterval(() => {
      const cur = stateRef.current;
      if (!cur.pendingPay) return;
      if (Date.now() < cur.pendingPay.autoPayAt) return;
      const order = cur.pendingPay.order;
      setState((s) => {
        const plan = planOf(order.tier);
        const base = s.expiry && s.expiry > now() ? s.expiry : now();
        const nextExpiry = addMonths(base, order.months);
        const nextTier = tierRank(order.tier) > tierRank(s.tier) ? order.tier : s.tier;
        return {
          ...s,
          tier: nextTier,
          expiry: nextExpiry,
          firstUsed: s.firstUsed || order.kind === "first",
          pendingPay: null,
          source: "purchase",
          orders: s.orders.map((o) => (o.order_no === order.order_no ? { ...o, status: "paid", paid_at: now() } : o)),
          notices: [
            {
              id: (s.notices[0]?.id ?? 0) + 1,
              title: `${plan.name}（${plan.subtitle}）已开通`,
              body: `订单 ${order.order_no}，${monthsLabel(order.months)}，有效期至 ${fmtDateTime(nextExpiry)}。到期不自动续费。`,
              time: now(),
              unread: true,
            },
            ...s.notices,
          ],
        };
      });
      setDialog(null);
      setMemberTab("overview");
      notify("支付成功，会员权益已到账");
    }, 600);
    return () => clearInterval(t);
  }, [state.pendingPay]);

  function startPurchase(plan: Plan, months: number, first: boolean) {
    const list = first ? (plan.first ?? 0) : periodPrice(plan, months);
    const offset = Math.floor(Math.random() * 32);
    const order: OrderRow = {
      order_no: orderNo(),
      tier: plan.tier,
      months,
      list,
      pay: list + offset,
      kind: first ? "first" : "regular",
      status: "pending",
      created_at: now(),
      expires_at: now() + 15 * 60_000,
      paid_at: null,
    };
    setState((s) => ({
      ...s,
      orders: [order, ...s.orders],
      pendingPay: { order, autoPayAt: now() + 16_000 },
    }));
    setDialog({ kind: "pay" });
  }

  function cancelPending() {
    setState((s) => {
      if (!s.pendingPay) return s;
      return {
        ...s,
        pendingPay: null,
        orders: s.orders.map((o) => (o.order_no === s.pendingPay!.order.order_no ? { ...o, status: "cancelled" } : o)),
      };
    });
    setDialog(null);
    notify("订单已关闭，未扣款");
  }

  function markPaidNow() {
    setState((s) => (s.pendingPay ? { ...s, pendingPay: { ...s.pendingPay, autoPayAt: now() } } : s));
    setMemberTab("overview");
  }

  function dismissNotice() {
    setState((s) => ({ ...s, dismissedNotice: true }));
    notify("已收起提示卡，仍可在通知记录中查看");
  }

  function expireDemo() {
    setScenario("expired");
    setState((s) => {
      const p = planOf("free");
      return {
        ...s,
        tier: "free",
        expiry: null,
        tasks: Math.min(s.tasks, p.tasks),
        accounts: Math.min(s.accounts, p.accounts),
        source: "none",
        paused: 3,
        notices: [
          {
            id: (s.notices[0]?.id ?? 0) + 1,
            title: `1 个月 ${planOf(s.tier).name} 已到期，已回落到 Free`,
            body: `超出 Free 上限的云端任务已暂停：你原有 ${s.tasks} 个云端任务，Free 可保留 ${p.tasks} 个，已按要求保留 1 个。配置与凭据保留 30 天，续费即可恢复。`,
            time: now(),
            unread: true,
          },
          ...s.notices,
        ],
      };
    });
    setDialog(null);
    notify("演示：会员已到期并回落到 Free");
  }

  const unread = state.notices.filter((n) => n.unread).length;
  const active = state.expiry && state.expiry > now();
  const left = state.expiry ? daysLeft(state.expiry) : null;

  return (
    <div className="app">
      <header className="topbar" data-tauri-drag-region="false">
        <div className="topbar-inner shell-width">
          <div className="brand">
            <img className="brand-mark" src={"data:image/svg+xml," + encodeURIComponent(logo)} alt="" />
            <span>TimerBox</span>
          </div>
          <nav className="workspace-nav" aria-label="工作区">
            {MENU.map((item) => (
              <button
                key={item.id}
                type="button"
                aria-current={view === item.id ? "page" : undefined}
                aria-controls={`view-${item.id}`}
                onClick={() => setView(item.id)}
              >
                {item.id === "plan" && <CalendarClock size={16} />}
                {item.id === "accounts" && <UsersRound size={16} />}
                {item.id === "logs" && <History size={16} />}
                {item.id === "settings" && <Settings2 size={16} />}
                {item.label}
              </button>
            ))}
          </nav>
          <div className="topbar-right">
            <button
              type="button"
              className="btn btn-ghost btn-sm cloud-entry"
              aria-current={view === "cloud" ? "page" : undefined}
              aria-controls="view-cloud"
              onClick={() => setView("cloud")}
            >
              <Cloud size={15} aria-hidden="true" />云端
              {unread > 0 ? <span className="membership-unread" aria-label={`${unread} 条未读通知`}>{unread}</span> : null}
            </button>
            <div className="theme-switch" role="group" aria-label="界面主题">
              <button type="button" aria-pressed={mode === "dark"} title="切换深色" onClick={() => setMode("dark")}>
                <Moon size={14} /><span>深色</span>
              </button>
              <button type="button" aria-pressed={mode === "light"} title="切换浅色" onClick={() => setMode("light")}>
                <Sun size={14} /><span>浅色</span>
              </button>
            </div>
            <div className="window-controls" data-tauri-drag-region="false">
              <button type="button" className="win-btn" title="最小化" aria-label="最小化"><Minus size={14} /></button>
              <button type="button" className="win-btn" title="最大化" aria-label="最大化窗口"><Square size={12} /></button>
              <button type="button" className="win-btn win-close" title="关闭" aria-label="关闭窗口"><X size={15} /></button>
            </div>
          </div>
        </div>
      </header>

      <main className="app-main">
        <div className="shell-width workspace">
          {view === "cloud" ? (
            <section className="secondary" id="view-cloud" aria-labelledby="cloud-center-heading">
              <div className="membership-demo-bar" role="group" aria-label="演示场景（仅设计稿）">
                <span className="membership-demo-label">设计稿预览 · 切换场景</span>
                {SCENARIOS.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    className="membership-demo-chip"
                    aria-pressed={scenario === item.id}
                    onClick={() => applyScenario(item.id)}
                  >
                    <strong>{item.label}</strong>
                    <small>{item.hint}</small>
                  </button>
                ))}
              </div>
              <div className="page-head cloud-center-head">
                <div>
                  <h1 id="cloud-center-heading">云端中心</h1>
                  <p>退出账号后，已托管任务继续执行。</p>
                </div>
                <div className="cloud-center-actions">
                  <button className="btn btn-ghost btn-sm" onClick={() => notify("已刷新云端中心")}>
                    <RefreshCw size={14} />刷新
                  </button>
                  <button className="btn btn-ghost btn-sm" onClick={() => notify("演示：退出账号")}>
                    <LogOut size={14} />退出账号
                  </button>
                </div>
              </div>

              <div className="panel cloud-account-strip">
                <div><span className="cloud-online-dot" />lin@example.com</div>
                <span>书房电脑 · 云端已连接</span>
                <span>上次同步 {fmtDateTime(now() - 40_000)}</span>
                <span className="tag">{active ? TIER_LABEL[state.tier] : "Free"}</span>
              </div>

              <nav className="cloud-section-nav" role="tablist" aria-label="云端中心分区">
                {CLOUD_SECTIONS.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    id={`cloud-tab-${item.id}`}
                    aria-selected={section === item.id}
                    aria-controls={`cloud-panel-${item.id}`}
                    onClick={() => setSection(item.id)}
                  >
                    {item.label}
                  </button>
                ))}
                <button
                  type="button"
                  role="tab"
                  id="cloud-tab-admin"
                  aria-selected={section === "admin"}
                  aria-controls="cloud-panel-admin"
                  onClick={() => setSection("admin")}
                >
                  管理
                </button>
              </nav>

              <div className="cloud-tab-panel" id={`cloud-panel-${section}`} role="tabpanel" tabIndex={0}>
                {section === "admin" ? (
                  <AdminPanel
                    adminSection={adminSection}
                    setAdminSection={setAdminSection}
                    state={state}
                    notify={notify}
                    onGrant={(tier, months, label) => {
                      setState((s) => {
                        const base = s.expiry && s.expiry > now() ? s.expiry : now();
                        const end = addMonths(base, months);
                        return {
                          ...s,
                          tier: tierRank(tier) > tierRank(s.tier) ? tier : s.tier,
                          expiry: end,
                          source: "purchase",
                          notices: [
                            { id: (s.notices[0]?.id ?? 0) + 1, title: label, body: `已发放 ${months} 个月 ${TIER_LABEL[tier]}（${tierSub(tier)}），有效期至 ${fmtDateTime(end)}。`, time: now(), unread: true },
                            ...s.notices,
                          ],
                        };
                      });
                    }}
                  />
                ) : (
                  <>
                    {state.notices.some((n) => n.unread) && !state.dismissedNotice && (
                      <div className="notice-banner membership-notice" role="status">
                        <Bell size={16} aria-hidden="true" />
                        <div className="notice-banner-text">
                          <strong>{state.notices.find((n) => n.unread)?.title}</strong>
                          <span>{state.notices.find((n) => n.unread)?.body}</span>
                        </div>
                        <div className="cloud-center-actions">
                          <button className="btn btn-ghost btn-sm" onClick={() => setDialog({ kind: "notices" })}>全部通知</button>
                          <button className="btn btn-ghost btn-sm" onClick={dismissNotice}>知道了</button>
                        </div>
                      </div>
                    )}
                    <div className="cloud-stat-grid">
                      <button className="panel cloud-stat" onClick={() => setSection("tasks")}>
                        <span>云端执行</span>
                        <strong className="secondary-blue">{Math.min(state.tasks, limits.tasks)}</strong>
                        <small>{active ? `${TIER_LABEL[state.tier]} · 可用 ${limits.tasks} 个任务` : "Free · 可用 1 个任务"}</small>
                      </button>
                      <button className="panel cloud-stat" onClick={() => setSection("devices")}>
                        <span>设备</span>
                        <strong>1</strong>
                        <small>查看设备与关联任务</small>
                      </button>
                      <button className="panel cloud-stat" onClick={() => setSection("jobs")}>
                        <span>今日云端用量</span>
                        <strong>{state.runsToday} / {limits.runs}</strong>
                        <small>按北京时间统计 · 次日 00:00 重置</small>
                      </button>
                    </div>
                    <MembershipSummary
                      state={state}
                      active={!!active}
                      left={left}
                      onOpen={(target) => setMemberTab(target)}
                    />
                    <div className="panel cloud-list cloud-issues">
                      <h2>近期异常</h2>
                      <p className="cloud-center-empty">最近的作业和执行记录中暂无异常。</p>
                    </div>
                  </>
                )}
              </div>
            </section>
          ) : (
            <PlaceholderView view={view} />
          )}
        </div>
      </main>

      <footer className="app-footer">
        <div className="footer-inner shell-width">
          <span className="footer-status">
            <Clock3 size={14} aria-hidden="true" />4 项定时计划 · 6 个已启用账号
          </span>
          <div className="footer-actions">
            <span className="membership-draft-tag">会员设计稿 · 演示数据</span>
            <button className="footer-button" onClick={resetDemo}>
              <RotateCcw size={14} aria-hidden="true" />重置演示
            </button>
            <span className="update-badge" data-phase="idle"><FileText size={14} aria-hidden="true" />日志文件</span>
          </div>
        </div>
      </footer>

      {memberTab && (
        <BaseDialog className="location-dialog membership-upgrade-dialog" aria-label="会员中心" onDismiss={() => setMemberTab(null)}>
          <div className="membership-upgrade-head">
            <div>
              <h2>会员中心</h2>
              <p>预付到期不自动扣款，权益由服务端判定。</p>
            </div>
            <button className="icon-btn" type="button" aria-label="关闭会员中心" onClick={() => setMemberTab(null)}>
              <X size={18} aria-hidden="true" />
            </button>
          </div>
          <div className="membership-upgrade-body">
            <MembershipCard
              state={state}
              active={!!active}
              left={left}
              onOpenPlans={() => setMemberTab("plans")}
              onOpenOrders={() => setMemberTab("orders")}
              onRedeem={() => setDialog({ kind: "redeem" })}
              onNotices={() => setDialog({ kind: "notices" })}
              onKeepChoice={() => setDialog({ kind: "downgrade" })}
            />
            {memberTab === "plans" && (
              <PlanCompare
                state={state}
                active={!!active}
                onBuy={startPurchase}
                onRedeem={() => setDialog({ kind: "redeem" })}
              />
            )}
            {memberTab === "orders" && (
              <OrdersTable
                state={state}
                onReopen={() => {
                  if (state.pendingPay) setDialog({ kind: "pay" });
                  else notify("没有待支付订单");
                }}
                onCancel={cancelPending}
              />
            )}
            <UsageCard state={state} limits={limits} />
            {state.tier === "free" && (
              <div className="panel membership-upgrade-hint">
                <div>
                  <strong>{state.paused > 0 ? `恢复被暂停的 ${state.paused} 个任务` : "需要更多云端托管任务？"}</strong>
                  <p>{state.paused > 0 ? "升级后立即可用：Starter 5 个 / Plus 15 个云端任务。到期不自动续费。" : "Free 可保留 1 个云端任务；升级后可同时托管更多任务、账号与设备。到期不自动续费。"}</p>
                </div>
                <button className="btn btn-primary btn-sm" onClick={() => setMemberTab("plans")}>
                  查看套餐
                </button>
              </div>
            )}
          </div>
        </BaseDialog>
      )}
      {memberTab && dialog?.kind === "pay" && state.pendingPay && (
        <PayDialog
          state={state}
          order={state.pendingPay.order}
          onClose={cancelPending}
          onCancel={cancelPending}
          onPaid={markPaidNow}
        />
      )}
      {dialog?.kind === "redeem" && (
        <RedeemDialog
          state={state}
          onClose={() => setDialog(null)}
          onRedeemed={(tier, months, end) => {
            setState((s) => ({
              ...s,
              tier: tierRank(tier) > tierRank(s.tier) ? tier : s.tier,
              expiry: end,
              source: "code",
              notices: [
                { id: (s.notices[0]?.id ?? 0) + 1, title: `兑换码已到账：${TIER_LABEL[tier]} ${tierSub(tier)}`, body: `增加 ${monthsLabel(months)}，新的到期时间 ${fmtDateTime(end)}。`, time: now(), unread: true },
                ...s.notices,
              ],
            }));
            setDialog(null);
            notify("兑换成功，会员权益已到账");
          }}
        />
      )}
      {dialog?.kind === "notices" && (
        <NoticesDialog
          notices={state.notices}
          onClose={() => setDialog(null)}
          onReadAll={() => {
            setState((s) => ({ ...s, notices: s.notices.map((n) => ({ ...n, unread: false })), dismissedNotice: true }));
            setDialog(null);
            notify("已标记全部为已读");
          }}
        />
      )}
      {dialog?.kind === "downgrade" && (
        <DowngradeDialog
          onClose={() => setDialog(null)}
          onExpire={expireDemo}
          onPlans={() => { setDialog(null); setMemberTab("plans"); }}
        />
      )}

      {toast && (
        <div className={`toast${toast.tone === "error" ? " toast-error" : ""}`} role={toast.tone === "error" ? "alert" : "status"}>
          {toast.text}
        </div>
      )}
    </div>
  );
}

function PlaceholderView({ view }: { view: View }) {
  const meta: Record<Exclude<View, "cloud">, { title: string; hint: string }> = {
    plan: { title: "计划", hint: "这是现有计划页。会员设计稿聚焦「云端中心」里的会员卡、套餐比较、支付与兑换；计划页保持原样。" },
    accounts: { title: "账号", hint: "账号页保持原样；会员额度口径按凭据行数计。" },
    logs: { title: "执行日志", hint: "执行日志保持原样；套餐到期不会删除已有日志，按保留期规则清理。" },
    settings: { title: "设置", hint: "设置页保持原样；云端服务器地址与主题切换照旧。" },
  };
  const page = view === "plan" || view === "accounts" || view === "logs" || view === "settings" ? meta[view] : null;
  if (!page) return null;
  return (
    <section className="secondary" id={`view-${view}`}>
      <div className="page-head">
        <div>
          <h1>{page.title}</h1>
        </div>
      </div>
      <div className="panel membership-placeholder">
        <Info size={16} aria-hidden="true" />
        <span>{page.hint}</span>
      </div>
    </section>
  );
}

/**
 * 云端中心概览里的只读会员摘要卡：档位、到期、占用指标与入口链接。
 * 会员操作（套餐比较、订单、推荐、通知、保留项、兑换、支付）统一收进会员中心弹框，
 * 避免云端中心与弹框两套会员页面并行（对应真实实现 src/App/views/MembershipSummary.tsx）。
 */
function MembershipSummary({
  state,
  active,
  left,
  onOpen,
}: {
  state: DemoState;
  active: boolean;
  left: number | null;
  onOpen: (target: "overview" | "plans" | "orders" | "referral") => void;
}) {
  const plan = planOf(active ? state.tier : "free");
  const expiring = active && left !== null && left <= 7 && left >= 0;
  const unread = state.notices.filter((n) => n.unread).length;
  return (
    <section className="membership-card membership-summary panel" aria-label="会员摘要">
      <div className="membership-card-main">
        <div className="membership-tier">
          <span className="membership-tier-badge"><Crown size={18} aria-hidden="true" /></span>
          <div>
            <div className="membership-tier-line">
              <strong>{plan.name}</strong>
              <span>{plan.subtitle}</span>
              {active ? <span className="secondary-badge ok">生效中</span> : <span className="secondary-badge">免费档</span>}
            </div>
            <p>
              {active
                ? `到期时间 ${fmtDate(state.expiry ?? 0)}${left !== null && left >= 0 ? ` · 还剩 ${left} 天` : ""} · 到期不自动扣款`
                : "Free 免费版 · 1 个云端任务 / 3 个云端账号 / 30 次/日"}
            </p>
          </div>
        </div>
        <div className="membership-card-actions">
          <button className="btn btn-primary btn-sm" onClick={() => onOpen("plans")}>
            {active ? "续费 / 升级" : "升级会员"}
          </button>
          <button className="btn btn-ghost btn-sm" onClick={() => onOpen("overview")}>
            <Ticket size={14} aria-hidden="true" />兑换会员码
          </button>
        </div>
      </div>
      {expiring && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>
            {left === 0 ? "会员今天到期" : `会员 ${left} 天后到期`}（{fmtDate(state.expiry ?? 0)}）。到期后回落到 Free：1 个云端任务 / 3 个账号 / 30 次/日，不自动扣款；超出上限的云端任务会暂停（不删除），可提前到会员中心选择保留项。
          </span>
          <div className="membership-expiring-actions">
            <button className="btn btn-primary btn-sm" onClick={() => onOpen("plans")}>续费 1 个月</button>
            <button className="btn btn-ghost btn-sm" onClick={() => onOpen("plans")}>比较其他套餐</button>
          </div>
        </div>
      )}
      {state.expiry && left !== null && left <= 0 && !active && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>会员已到期。配置与凭据保留 30 天，续费即可恢复；正在按 Free 规则执行。</span>
          <div className="membership-expiring-actions">
            <button className="btn btn-primary btn-sm" onClick={() => onOpen("plans")}>选择套餐续费</button>
          </div>
        </div>
      )}
      {!active && state.paused > 0 && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>Free 只能保留 1 个云端任务：「午后步数同步」继续执行，其余 {state.paused} 个已暂停。配置与凭据保留 30 天，续费或升级即可恢复。</span>
          <div className="membership-expiring-actions">
            <button className="btn btn-ghost btn-sm" onClick={() => onOpen("overview")}>选择保留任务</button>
            <button className="btn btn-ghost btn-sm" onClick={() => onOpen("plans")}>比较其他套餐</button>
          </div>
        </div>
      )}
      <div className="membership-metrics">
        <Metric label="云端任务" value={`${Math.min(state.tasks, plan.tasks)} / ${plan.tasks}`} warn={state.tasks >= plan.tasks} />
        <Metric label="云端账号" value={`${Math.min(state.accounts, plan.accounts)} / ${plan.accounts}`} warn={state.accounts >= plan.accounts} />
        <Metric label="绑定设备" value={`${state.devices} / ${plan.devices}`} warn={state.devices >= plan.devices} />
        <Metric label="今日执行" value={`${state.runsToday} / ${plan.runs}`} warn={state.runsToday >= plan.runs} />
      </div>
      <p className="membership-summary-note">本地功能始终免费，不受会员影响。</p>
      <div className="membership-card-foot">
        <div className="membership-card-links">
          <button className="secondary-link" onClick={() => onOpen("orders")}>订单记录</button>
          <button className="secondary-link" onClick={() => onOpen("referral")}>推荐有礼</button>
          <button className="secondary-link" onClick={() => onOpen("overview")}>通知记录{unread > 0 ? `（${unread} 未读）` : ""}</button>
        </div>
      </div>
    </section>
  );
}

function MembershipCard({
  state,
  active,
  left,
  onOpenPlans,
  onOpenOrders,
  onRedeem,
  onNotices,
  onKeepChoice,
}: {
  state: DemoState;
  active: boolean;
  left: number | null;
  onOpenPlans: () => void;
  onOpenOrders: () => void;
  onRedeem: () => void;
  onNotices: () => void;
  onKeepChoice: () => void;
}) {
  const plan = planOf(active ? state.tier : "free");
  const sourceLabel =
    state.source === "launch"
      ? "首发赠送（老用户过渡）"
      : state.source === "register"
        ? "新用户注册赠送"
        : state.source === "purchase"
          ? "购买"
          : state.source === "code"
            ? "兑换码"
            : "免费版";
  const expiring = active && left !== null && left <= 7 && left >= 0;
  return (
    <section className="membership-card panel" aria-label="当前会员">
      <div className="membership-card-main">
        <div className="membership-tier">
          <span className="membership-tier-badge"><Crown size={18} aria-hidden="true" /></span>
          <div>
            <div className="membership-tier-line">
              <strong>{plan.name}</strong>
              <span>{plan.subtitle}</span>
              {active ? <span className="secondary-badge ok">生效中</span> : <span className="secondary-badge">免费档</span>}
            </div>
            <p>
              {active
                ? `到期时间 ${fmtDate(state.expiry ?? 0)}${left !== null && left >= 0 ? ` · 还剩 ${left} 天` : ""} · 到期不自动扣款`
                : "Free 免费版 · 1 个云端任务 / 3 个云端账号 / 30 次/日"}
            </p>
            {state.source !== "none" && (
              <p className="membership-source">来源：{sourceLabel}{state.source === "purchase" || state.source === "code" ? "（不延长首购资格）" : ""}</p>
            )}
          </div>
        </div>
        <div className="membership-card-actions">
          <button className="btn btn-primary btn-sm" onClick={onOpenPlans}>
            {active ? "续费 / 升级" : "升级会员"}
          </button>
          <button className="btn btn-ghost btn-sm" onClick={onRedeem}>
            <Ticket size={14} aria-hidden="true" />兑换会员码
          </button>
        </div>
      </div>
      {expiring && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>
            {left === 0 ? "会员今天到期" : `会员 ${left} 天后到期`}（{fmtDate(state.expiry ?? 0)}）。到期后回落到 Free：1 个云端任务 / 3 个账号 / 30 次/日；超出上限的任务会暂停，由你选择保留项，不静默删除。
          </span>
          <div className="membership-expiring-actions">
            <button className="btn btn-ghost btn-sm" onClick={onKeepChoice}>保留任务</button>
            <button className="btn btn-ghost btn-sm" onClick={onOpenPlans}>续费</button>
          </div>
        </div>
      )}
      {state.expiry && left !== null && left <= 0 && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>会员已到期。配置与凭据保留 30 天，续费即可恢复；正在按 Free 规则执行。</span>
        </div>
      )}
      {!active && state.paused > 0 && (
        <div className="membership-expiring" role="status">
          <CircleAlert size={15} aria-hidden="true" />
          <span>Free 只能保留 1 个云端任务：「午后步数同步」继续执行，其余 {state.paused} 个已暂停。配置与凭据保留 30 天，续费或升级即可恢复。</span>
          <div className="membership-expiring-actions">
            <button className="btn btn-ghost btn-sm" onClick={onOpenPlans}>查看套餐</button>
          </div>
        </div>
      )}
      <div className="membership-metrics">
        <Metric label="云端任务" value={`${Math.min(state.tasks, plan.tasks)} / ${plan.tasks}`} />
        <Metric label="云端账号" value={`${Math.min(state.accounts, plan.accounts)} / ${plan.accounts}`} />
        <Metric label="绑定设备" value={`${state.devices} / ${plan.devices}`} />
        <Metric label="今日执行" value={`${state.runsToday} / ${plan.runs}`} />
      </div>
      <div className="membership-card-foot">
        <span><BadgeCheck size={14} aria-hidden="true" />本地功能始终免费，不受会员影响</span>
        <div className="membership-card-links">
          <button className="secondary-link" onClick={onOpenOrders}>订单记录</button>
          <button className="secondary-link" onClick={onNotices}>通知记录{state.notices.some((n) => n.unread) ? `（${state.notices.filter((n) => n.unread).length} 未读）` : ""}</button>
        </div>
      </div>
    </section>
  );
}

function Metric({ label, value, warn = false }: { label: string; value: string; warn?: boolean }) {
  return (
    <div className="membership-metric">
      <span>{label}</span>
      <strong className={warn ? "is-warn" : undefined}>{value}</strong>
    </div>
  );
}

function PlanCompare({
  state,
  active,
  onBuy,
  onRedeem,
}: {
  state: DemoState;
  active: boolean;
  onBuy: (plan: Plan, months: number, first: boolean) => void;
  onRedeem: () => void;
}) {
  const [months, setMonths] = useState(1);
  const [onlyDiff, setOnlyDiff] = useState(false);
  const currentTier = active ? state.tier : "free";
  const period = periodOf(months);
  const firstEligible = !state.firstUsed && months === 1;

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
        </div>
      </div>
      <div className="membership-plan-grid">
        {PLANS.map((plan) => {
          const isCurrent = plan.tier === currentTier;
          const paid = plan.tier !== "free";
          const price = periodPrice(plan, months);
          const first = firstEligible && plan.first ? plan.first : null;
          const perMonth = months > 1 ? Math.round(price / months) : plan.monthly;
          // 当前档必须还能续费：只有严格低于当前档的套餐才禁用（与真实实现 PlanCompare 同口径）
          const higher = tierRank(plan.tier) < tierRank(currentTier as Tier);
          return (
            <article key={plan.tier} className={"membership-plan" + (plan.featured ? " is-featured" : "") + (isCurrent ? " is-current" : "")}>
              {plan.featured && <span className="membership-plan-flag">主流推荐</span>}
              {isCurrent && <span className="membership-plan-flag is-current">当前</span>}
              <header>
                <h3>{plan.name} <small>{plan.subtitle}</small></h3>
                <p>{plan.blurb}</p>
              </header>
              <div className="membership-price">
                {paid ? (
                  <>
                    <strong>{yuan(first ?? price)}</strong>
                    <span>{months > 1 ? ` / ${period.short}` : " / 月"}</span>
                    {first && price !== first && <del>{yuan(price)}</del>}
                  </>
                ) : (
                  <strong>¥0</strong>
                )}
              </div>
              <p className="membership-price-note">
                {paid
                  ? first
                    ? "首购特价 · 首单月付"
                    : months > 1
                      ? `约 ${yuan(perMonth)} / 月${period.discount ? ` · ${period.discount}` : ""}`
                      : "月付原价"
                  : "永久免费"}
              </p>
              <ul>
                <li><Check size={14} aria-hidden="true" />{plan.tasks} 个云端托管任务</li>
                <li><Check size={14} aria-hidden="true" />{plan.accounts} 个云端账号</li>
                <li><Check size={14} aria-hidden="true" />{plan.devices} 台绑定设备</li>
                <li><Check size={14} aria-hidden="true" />每日 {plan.runs} 次云端执行</li>
                <li><Check size={14} aria-hidden="true" />日志保留 {plan.retention} 天</li>
                {plan.webhook && <li><Check size={14} aria-hidden="true" />Webhook 通知</li>}
                {plan.batch && <li><Check size={14} aria-hidden="true" />多账号批量创建</li>}
                {plan.supportHours > 0 && <li><Check size={14} aria-hidden="true" />人工支持 {plan.supportHours} 小时内</li>}
              </ul>
              {paid ? (
                <button
                  className={"btn btn-sm " + (isCurrent || plan.featured ? "btn-primary" : "btn-ghost")}
                  disabled={higher}
                  onClick={() => onBuy(plan, months, !!first)}
                >
                  {higher ? "当前档位更高" : isCurrent ? "续费此档" : `订阅 ${plan.name}`}
                </button>
              ) : (
                <button className="btn btn-ghost btn-sm" disabled>{isCurrent ? "当前档位" : "免费档"}</button>
              )}
            </article>
          );
        })}
      </div>
      <div className="membership-plans-foot">
        <button className="btn btn-ghost btn-sm" onClick={() => setOnlyDiff((v) => !v)} aria-pressed={onlyDiff}>
          {onlyDiff ? "隐藏说明" : "查看权益说明"}
        </button>
        <p>
          首购价仅首单月付且退款不恢复；后续续费按牌价。<button className="secondary-link" onClick={onRedeem}>有兑换码？去兑换</button>
        </p>
      </div>
      {onlyDiff && (
        <dl className="membership-faq">
          <div><dt>怎么续费？</dt><dd>预付到期不自动扣款；到期前 7 天起在云端中心与通知记录提醒，由你主动续费。续费从当前有效期末顺延，过期后从支付确认时刻起算。</dd></div>
          <div><dt>到期会怎样？</dt><dd>回落到 Free：1 个云端任务 / 3 个账号 / 30 次每日执行。超出上限的云端任务会暂停并让你选择保留项，配置与凭据保留 30 天，不静默删除。</dd></div>
          <div><dt>怎么退款？</dt><dd>购买后 7 天内、未产生云端执行可申请人工退款，全额退；首版不提供票据。退款不恢复首购资格。</dd></div>
          <div><dt>怎么付款？</dt><dd>支付宝扫码，按订单页显示的金额付款（含几分钱唯一偏移）；服务端查账到账后自动开通，通常 1–2 分钟，最晚 10 分钟。</dd></div>
        </dl>
      )}
    </section>
  );
}

function UsageCard({ state, limits }: { state: DemoState; limits: { tasks: number; accounts: number; devices: number; runs: number } }) {
  const rows = [
    { label: "云端任务", used: state.tasks, limit: limits.tasks },
    { label: "云端账号（按凭据条数）", used: state.accounts, limit: limits.accounts },
    { label: "绑定设备", used: state.devices, limit: limits.devices },
    { label: "今日执行", used: state.runsToday, limit: limits.runs },
  ];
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
          const pct = Math.min(100, Math.round((row.used / row.limit) * 100));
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
      {rows.some((row) => row.used / row.limit >= 0.8) && (
        <p className="membership-usage-warn" role="status">
          <Info size={14} aria-hidden="true" />
          今日执行额度已用 80% 以上，北京时间次日 00:00 重置；超出后今日不再新建云端作业，已排队的不受影响。
        </p>
      )}
    </section>
  );
}

function OrdersTable({ state, onReopen, onCancel }: { state: DemoState; onReopen: () => void; onCancel: () => void }) {
  const STATUS: Record<OrderRow["status"], string> = {
    pending: "待支付", paid: "已支付", cancelled: "已关闭", expired: "已过期", refunded: "已退款",
  };
  return (
    <section className="panel cloud-list membership-orders" aria-label="订单记录">
      <h2>订单记录</h2>
      {state.orders.length === 0 ? (
        <p className="cloud-center-empty">还没有订单。选择套餐后会在下单页看到支付宝扫码与唯一应付金额。</p>
      ) : (
        <div className="membership-table-wrap">
          <table className="membership-table">
            <thead>
              <tr><th>订单号</th><th>套餐</th><th>周期</th><th>实付</th><th>状态</th><th>创建时间</th><th /></tr>
            </thead>
            <tbody>
              {state.orders.map((o) => (
                <tr key={o.order_no}>
                  <td><code>{o.order_no}</code></td>
                  <td>{TIER_LABEL[o.tier]} {tierSub(o.tier)}</td>
                  <td>{monthsLabel(o.months)}</td>
                  <td>{yuan(o.pay)}{o.kind === "first" ? <span className="tag tag-warn">首购</span> : null}</td>
                  <td><span className={"secondary-badge " + (o.status === "paid" ? "ok" : o.status === "pending" ? "warn" : "")}>{STATUS[o.status]}</span></td>
                  <td>{fmtDateTime(o.created_at)}</td>
                  <td>
                    {o.status === "pending" && (
                      <span className="membership-row-actions">
                        <button className="btn btn-ghost btn-sm" onClick={onReopen}>继续支付</button>
                        <button className="btn btn-ghost btn-sm" onClick={onCancel}>关闭</button>
                      </span>
                    )}
                    {o.status === "paid" && <span className="muted">实付 {yuan(o.pay)}</span>}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <p className="membership-orders-note">7 天内未产生云端执行的已支付订单可申请人工退款；没有「取消自动续费」入口，因为首版不自动扣款。</p>
    </section>
  );
}

function PayDialog({
  state,
  order,
  onClose,
  onCancel,
  onPaid,
}: {
  state: DemoState;
  order: OrderRow;
  onClose: () => void;
  onCancel: () => void;
  onPaid: () => void;
}) {
  const plan = planOf(order.tier);
  const [left, setLeft] = useState(Math.max(0, Math.floor((order.expires_at - now()) / 1000)));
  const [copied, setCopied] = useState(false);
  const [elapsed, setElapsed] = useState(0);
  useEffect(() => {
    const t = window.setInterval(() => {
      setLeft(Math.max(0, Math.floor((order.expires_at - now()) / 1000)));
      setElapsed((v) => v + 1);
    }, 1000);
    return () => clearInterval(t);
  }, [order.expires_at]);
  const mm = String(Math.floor(left / 60)).padStart(2, "0");
  const ss = String(left % 60).padStart(2, "0");
  const target = addMonths(state.expiry && state.expiry > now() ? state.expiry : now(), order.months);
  async function copy() {
    const text = (order.pay / 100).toFixed(2);
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  }
  return (
    <BaseDialog className="location-dialog membership-pay-dialog" aria-label="订单支付" onDismiss={onCancel}>
      <div className="membership-pay">
        <header className="membership-pay-head">
          <div>
            <h2>扫码支付</h2>
            <p>订单 {order.order_no} · {plan.name}（{plan.subtitle}）· {monthsLabel(order.months)}</p>
          </div>
          <button className="icon-btn" aria-label="关闭订单" onClick={onClose}><X size={16} /></button>
        </header>
        <div className="membership-pay-body">
          <div className="membership-pay-qr" aria-hidden="true">
            <QrPlaceholder pay={order.pay} />
          </div>
          <div className="membership-pay-info">
            <div className="membership-amount">
              <span>本单应付</span>
              <strong>{yuan(order.pay)}</strong>
              <button className="btn btn-ghost btn-sm" onClick={() => void copy()}>
                {copied ? <Check size={14} /> : <Copy size={14} />}{copied ? "已复制金额" : "复制金额"}
              </button>
            </div>
            <p className="membership-pay-warn">
              <CircleAlert size={15} aria-hidden="true" />
              必须按显示金额付款。末尾几分钱是本订单的唯一标识，多付、少付或扫旧码会进入人工核对，不会自动开通。
            </p>
            <dl>
              <div><dt>套餐</dt><dd>{plan.name}（{plan.subtitle}）</dd></div>
              <div><dt>时长</dt><dd>{monthsLabel(order.months)}</dd></div>
              <div><dt>牌价</dt><dd>{order.kind === "first" ? <>首购 {yuan(order.list)}（续费 {yuan(periodPrice(plan, 1))}/月）</> : yuan(order.list)}</dd></div>
              <div><dt>含识别尾差</dt><dd>+{yuan(order.pay - order.list)}（用于唯一匹配到账）</dd></div>
              <div><dt>生效</dt><dd>{fmtDateTime(now())}（原到期 {state.expiry ? fmtDate(state.expiry) : "无"}）</dd></div>
              <div><dt>预计到期</dt><dd>{fmtDateTime(target)}</dd></div>
              <div><dt>续费</dt><dd>到期不自动扣款</dd></div>
            </dl>
          </div>
        </div>
        <div className="membership-pay-status" role="status">
          <div>
            {elapsed < 3 ? (
              <><Clock3 size={15} aria-hidden="true" /><span>正在确认付款… 请用支付宝扫码支付，付款后自动到账 {yuan(order.pay)}</span></>
            ) : (
              <><RefreshCw size={15} aria-hidden="true" className="membership-spin" /><span>正在确认付款… 已等待 {elapsed} 秒，通常 1–2 分钟到账，最晚 10 分钟</span></>
            )}
          </div>
          <span className="membership-pay-timer">订单剩余 {mm}:{ss}</span>
        </div>
        <footer className="membership-pay-foot">
          <p>已付款但没到账？提供支付宝交易号或付款时间，由管理员人工核对。</p>
          <div className="cloud-access-actions">
            <button className="btn btn-ghost" type="button" onClick={onCancel}>关闭订单</button>
            <button className="btn btn-primary" type="button" onClick={onPaid}>我已完成付款</button>
          </div>
        </footer>
      </div>
    </BaseDialog>
  );
}

/** 设计稿里不生成真实二维码图片：用可辨识的二维码占位图案 + 金额 */
function QrPlaceholder({ pay }: { pay: number }) {
  const cells = 21;
  const seed = String(pay) + pay;
  const on = (r: number, c: number) => {
    const finder = (rr: number, cc: number) => {
      const inFinder =
        (rr < 7 && cc < 7) || (rr < 7 && cc >= cells - 7) || (rr >= cells - 7 && cc < 7);
      if (!inFinder) return null;
      const local = (rr: number, cc: number, base: number) => {
        const r = rr - base;
        const c = cc - base;
        if (r === 0 || r === 6 || c === 0 || c === 6) return true;
        return r >= 2 && r <= 4 && c >= 2 && c <= 4;
      };
      if (rr < 7 && cc < 7) return local(rr, cc, 0);
      if (rr < 7 && cc >= cells - 7) return local(rr, cc, 0) || local(rr, cc - (cells - 7), 0);
      return local(rr, cc, 0) || local(rr - (cells - 7), cc, 0);
    };
    const f = finder(r, c);
    if (f !== null) return f;
    let h = 7;
    for (let i = 0; i < seed.length; i++) h = (h * 33 + seed.charCodeAt(i) * (r + 3) + c * 31 + r * 13) % 1009;
    return (h ^ (r * c * 7)) % 2 === 0;
  };
  const rects: React.ReactElement[] = [];
  for (let r = 0; r < cells; r++) {
    for (let c = 0; c < cells; c++) {
      if (on(r, c)) rects.push(<rect key={`${r}-${c}`} x={c} y={r} width={1} height={1} />);
    }
  }
  return (
    <svg viewBox={`-2 -2 ${cells + 4} ${cells + 4}`} width="188" height="188" role="img" aria-label="支付宝收款码占位图（设计稿示意）">
      <rect x={-2} y={-2} width={cells + 4} height={cells + 4} rx="2.5" fill="#fff" />
      <g fill="#111">{rects}</g>
    </svg>
  );
}

function RedeemDialog({
  state,
  onClose,
  onRedeemed,
}: {
  state: DemoState;
  onClose: () => void;
  onRedeemed: (tier: Tier, months: number, end: number) => void;
}) {
  const [code, setCode] = useState("");
  const [step, setStep] = useState<"input" | "preview">("input");
  const [error, setError] = useState("");
  const demo = { tier: "plus" as Tier, months: 1 };
  let preview = null as null | { end: number };
  if (step === "preview") {
    const base = state.expiry && state.expiry > now() ? state.expiry : now();
    preview = { end: addMonths(base, demo.months) };
  }
  function check() {
    const v = code.trim().toUpperCase().replace(/[^A-Z0-9]/g, "");
    if (!v) { setError("请输入兑换码"); return; }
    if (v === "USED123456") { setError("这个码刚被别人用掉了，或已被停用。请联系发码管理员核对批次。"); return; }
    if (v === "EXPIRED123") { setError("兑换码已过期。批次截止后不能再兑换，请找管理员重新发一个。"); return; }
    if (v.startsWith("LIMIT")) { setError("同一用户经兑换码累计时长不能超过 365 天（已用 350 天，本次 +30 天超出）。"); return; }
    if (v !== "TBPLUS1M1") { setError("兑换码不存在，请检查大小写与连字符。"); return; }
    setError("");
    setStep("preview");
  }
  return (
    <BaseDialog className="location-dialog confirm-dialog membership-redeem-dialog" aria-label="兑换会员码" onDismiss={onClose}>
      <div className="panel cloud-login-card">
        <h2>兑换会员码</h2>
        {step === "input" ? (
          <>
            <p>输入你拿到的会员兑换码。先查看将兑换的套餐、时长和新的到期日，再确认兑换。</p>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                check();
              }}
            >
              <label className="cloud-login-field">
                <span>兑换码</span>
                <input
                  value={code}
                  onChange={(e) => setCode(e.target.value.toUpperCase())}
                  placeholder="如 TBPLUS1M1"
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={!!error}
                />
              </label>
              {error && <p className="cloud-error" role="alert">{error}</p>}
              <p className="hint">演示可用码：TBPLUS1M1（Plus 1 个月）。USED123456 / EXPIRED123 / LIMIT1 演示失败提示。</p>
              <div className="cloud-access-actions">
                <button className="btn btn-ghost" type="button" onClick={onClose}>取消</button>
                <button className="btn btn-primary" type="submit">预览</button>
              </div>
            </form>
          </>
        ) : (
          <>
            <p>兑换码有效。确认后立即到账，不可撤销。</p>
            <div className="membership-redeem-preview">
              <div><span>兑换的套餐</span><strong>{TIER_LABEL[demo.tier]}（{tierSub(demo.tier)}）</strong></div>
              <div><span>增加时长</span><strong>{monthsLabel(demo.months)}</strong></div>
              <div><span>当前到期</span><strong>{state.expiry ? fmtDateTime(state.expiry) : "无（当前为 Free）"}</strong></div>
              <div><span>新的到期</span><strong>{fmtDateTime(preview?.end ?? now())}</strong></div>
            </div>
            <p className="hint">兑换码权益按自然月顺延；同一用户经兑换码累计不超过 365 天。</p>
            <div className="cloud-access-actions">
              <button className="btn btn-ghost" type="button" onClick={() => setStep("input")}>返回修改</button>
              <button
                className="btn btn-primary"
                type="button"
                onClick={() => onRedeemed(demo.tier, demo.months, preview?.end ?? now())}
              >
                确认兑换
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
  onReadAll,
}: {
  notices: NoticeRow[];
  onClose: () => void;
  onReadAll: () => void;
}) {
  return (
    <BaseDialog className="location-dialog confirm-dialog membership-notices-dialog" aria-label="通知记录" onDismiss={onClose}>
      <div className="panel cloud-login-card membership-notice-card">
        <h2>通知记录</h2>
        <p>会员相关通知保留在这里，以后也能查到。</p>
        <ul className="membership-notice-list">
          {notices.map((n) => (
            <li key={n.id} className={n.unread ? "is-unread" : ""}>
              <div>
                <strong>{n.title}</strong>
                <span>{fmtDateTime(n.time)}</span>
              </div>
              <p>{n.body}</p>
            </li>
          ))}
        </ul>
        <div className="cloud-access-actions">
          <button className="btn btn-ghost" type="button" onClick={onClose}>关闭</button>
          <button className="btn btn-primary" type="button" onClick={onReadAll}>全部标为已读</button>
        </div>
      </div>
    </BaseDialog>
  );
}

function DowngradeDialog({
  onClose,
  onExpire,
  onPlans,
}: {
  onClose: () => void;
  onExpire: () => void;
  onPlans: () => void;
}) {
  const [keep, setKeep] = useState(1);
  return (
    <BaseDialog className="location-dialog confirm-dialog" aria-label="免费额度选择" onDismiss={onClose}>
      <div className="panel cloud-login-card membership-notice-card">
        <h2>到期后保留哪些云端任务？</h2>
        <p>到期后按 Free 规则执行：1 个云端任务 / 3 个账号 / 30 次每日执行。超出的 3 个云端任务会暂停，由你选择保留项，不会静默删除；配置与凭据保留 30 天。</p>
        <div className="membership-keep-list">
          <label><input type="radio" name="keep" checked={keep === 1} onChange={() => setKeep(1)} /><span>保留「午后步数同步」（其余 3 个暂停）</span></label>
          <label><input type="radio" name="keep" checked={keep === 2} onChange={() => setKeep(2)} /><span>暂不选择，等到期后再决定</span></label>
        </div>
        <div className="cloud-access-actions">
          <button className="btn btn-ghost" type="button" onClick={onPlans}>去续费</button>
          <button className="btn btn-primary" type="button" onClick={onExpire}>确认并模拟到期</button>
        </div>
      </div>
    </BaseDialog>
  );
}

function BaseDialog({
  className,
  onDismiss,
  children,
  ...rest
}: React.DialogHTMLAttributes<HTMLDialogElement> & { onDismiss?: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const el = ref.current!;
    if (!el.open) el.showModal();
    return () => el.close();
  }, []);
  return (
    <dialog
      ref={ref}
      className={className}
      onCancel={(e) => { e.preventDefault(); onDismiss?.(); }}
      onClick={(e) => { if (e.target === e.currentTarget) onDismiss?.(); }}
      {...rest}
    >
      {children}
    </dialog>
  );
}

function AdminPanel({
  adminSection,
  setAdminSection,
  state,
  notify,
  onGrant,
}: {
  adminSection: AdminSection;
  setAdminSection: (s: AdminSection) => void;
  state: DemoState;
  notify: (text: string, tone?: "error") => void;
  onGrant: (tier: Tier, months: number, label: string) => void;
}) {
  const [batchKey, setBatchKey] = useState("launch_gift_2026");
  const [grantTier, setGrantTier] = useState<Tier>("plus");
  const [grantMonths, setGrantMonths] = useState(1);
  const [generated, setGenerated] = useState<string[]>([]);
  const [codeTier, setCodeTier] = useState<Tier>("plus");
  const [codeMonths, setCodeMonths] = useState(1);
  const [codeCount, setCodeCount] = useState("5");
  const [unmatched, setUnmatched] = useState([
    { id: 1, trade_no: "2026121922001456151613130999", amount: 691, trans_dt: "2026-12-19 21:48:12", other: "**辰(lin***@qq.com)", reason: "金额不符（应付 690 分）" },
    { id: 2, trade_no: "2026121922001456151613130777", amount: 190, trans_dt: "2026-12-19 21:15:30", other: "**雪(784***@qq.com)", reason: "订单已过期" },
  ]);
  const [linkTarget, setLinkTarget] = useState("");
  const tenants = [
    { id: 1, email: "admin@example.com", tier: "free", status: "管理员", expiry: 0 },
    { id: 2, email: "lin@example.com", tier: state.tier, status: "正常", expiry: state.expiry ?? 0 },
    { id: 3, email: "qiao@example.com", tier: "free", status: "正常", expiry: 0 },
    { id: 4, email: "ming@example.com", tier: "legacy_pro", status: "正常", expiry: 0 },
  ] as const;

  function genCodes() {
    const n = Math.max(1, Math.min(20, Number(codeCount) || 1));
    const out = Array.from({ length: n }, () => randomHex(10).toUpperCase());
    setGenerated(out);
    notify(`已生成 ${n} 个兑换码，原码只显示这一次`);
  }

  return (
    <div className="cloud-admin">
      <nav className="cloud-admin-nav" aria-label="管理页面" role="tablist">
        {ADMIN_SECTIONS.map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            type="button"
            role="tab"
            aria-selected={adminSection === id}
            aria-controls={`cloud-admin-${id}`}
            onClick={() => setAdminSection(id)}
          >
            <Icon size={15} aria-hidden="true" />{label}
            {id === "users" && <span>4</span>}
            {id === "audit" && <span>12</span>}
            {id === "membership" && <span>4</span>}
            {id === "orders" && <span>{state.orders.length + unmatched.length}</span>}
            {id === "codes" && <span>3</span>}
          </button>
        ))}
      </nav>

      {adminSection === "overview" && (
        <section className="cloud-admin-overview" id="cloud-admin-overview" role="tabpanel" aria-label="云端运营概览">
          <div className="cloud-admin-section-head">
            <div>
              <p className="cloud-admin-eyebrow">运营状态</p>
              <h2>服务运行情况</h2>
              <p>先处理异常，再查看用户、配额和系统变更。</p>
            </div>
            <button className="btn btn-ghost btn-sm" type="button" onClick={() => notify("已刷新管理数据")}>
              <RefreshCw size={14} aria-hidden="true" />刷新数据
            </button>
          </div>
          <div className="cloud-admin-kpis">
            <article className="is-primary"><strong>4 <small>/ 4</small></strong><span>注册用户 · 正常</span></article>
            <article><strong>1 <small>/ 1</small></strong><span>24 小时在线设备</span></article>
            <article><strong>4</strong><span>启用的云端任务</span></article>
            <article><strong>22</strong><span>今日执行记录</span></article>
          </div>
          <div className="cloud-admin-trends">
            <section className="cloud-admin-chart">
              <div className="cloud-admin-subhead">
                <div><h3>商业概览</h3><p>会员体系 · 开关关闭时只展示，不限制旧用户</p></div>
                <b>192 <small>元 实收（近 30 天）</small></b>
              </div>
              <div className="membership-admin-kpis">
                <div><span>有效付费会员</span><strong>3</strong></div>
                <div><span>新付费用户（30 天）</span><strong>2</strong></div>
                <div><span>退款</span><strong>0</strong></div>
                <div><span>到期用户</span><strong>1</strong></div>
              </div>
              <p className="membership-admin-note">套餐分布：Free 1 · Starter 1 · Plus 1 · Pro 1 · Legacy Pro 1。统计区间为近 30 天，分母为全部正常租户。</p>
            </section>
            <aside>
              <h3>需要关注</h3>
              <p>2 笔待认领流水待人工处理。</p>
              <p>首发赠送批次 <code>launch_gift_2026</code> 已发放 12 人，失败 0。</p>
              <small>开关 <code>membership_enabled</code> 当前关闭；关闭时 Free 沿用旧额度 10 任务 / 5 凭据。</small>
            </aside>
          </div>
        </section>
      )}

      {adminSection === "users" && (
        <section id="cloud-admin-users" role="tabpanel" aria-label="用户与邀请">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">账户运营</p><h2>租户与邀请</h2><p>管理注册用户、邀请入口和账号状态。</p></div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => notify("演示：刷新管理")}><RefreshCw size={14} />刷新管理</button>
            </div>
            <div className="cloud-admin-list-tools">
              <label className="cloud-admin-search">
                <span>搜索用户</span>
                <input type="search" placeholder="邮箱、编号、角色或来源" aria-label="搜索用户" />
              </label>
              <span className="cloud-admin-count">4 / 4 个用户</span>
            </div>
            {tenants.map((t) => (
              <div className="cloud-list-row" key={t.id}>
                <div>
                  <strong>{t.email}</strong>
                  <small>#{t.id} · {t.status} · 套餐 {tierLabel(t.tier)}{t.expiry ? ` · 到期 ${fmtDate(t.expiry)}` : ""}</small>
                </div>
                <span className="tag tag-online">正常</span>
                <button className="btn btn-ghost btn-sm" type="button" onClick={() => notify("演示：重置密码")}>重置密码</button>
              </div>
            ))}
          </div>
        </section>
      )}

      {adminSection === "platform" && (
        <section id="cloud-admin-platform" className="cloud-admin-platform" role="tabpanel" aria-label="平台设置">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head"><div><p className="cloud-admin-eyebrow">会员开关</p><h2>灰度与开关</h2><p>会员功能默认关闭；关闭时 Free 沿用旧额度（10 任务 / 5 凭据），打开后 Free 变为 1 任务 / 3 账号 / 30 次每日执行。</p></div></div>
            <div className="cloud-admin-form">
              <label>会员开关
                <select defaultValue="off">
                  <option value="off">关闭（默认）</option>
                  <option value="on">开启</option>
                </select>
              </label>
              <label>灰度名单
                <input defaultValue="10–20 个真实用户" />
              </label>
              <button className="btn btn-sm" type="button" onClick={() => notify("演示：保存开关（仅提示，不改状态）")}>保存</button>
            </div>
          </div>
        </section>
      )}

      {adminSection === "audit" && (
        <section id="cloud-admin-audit" role="tabpanel" aria-label="安全审计">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head"><div><p className="cloud-admin-eyebrow">变更记录</p><h2>最近审计</h2><p>查看管理员对注册、租户、站点和密钥做过的操作。</p></div></div>
            {[
              ["会员开关已关闭（灰度准备）", "刚刚 · 操作者 admin@example.com"],
              ["首发赠送批次 launch_gift_2026 已执行", "12 分钟前 · 操作者 admin@example.com"],
              ["生成兑换码 Plus 1 个月 × 5", "1 小时前 · 操作者 admin@example.com"],
            ].map(([title, detail]) => (
              <div className="cloud-list-row" key={title}>
                <div><strong>{title}</strong><small>{detail}</small></div>
              </div>
            ))}
          </div>
        </section>
      )}

      {adminSection === "membership" && (
        <section id="cloud-admin-membership" role="tabpanel" aria-label="会员管理">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">会员权益</p><h2>会员管理</h2><p>查看套餐、状态、到期时间、最近支付与用量；手工赠送必须填原因并记审计。</p></div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => notify("演示：导出会员名单")}><FileText size={14} />导出</button>
            </div>
            <div className="cloud-admin-list-tools">
              <label className="cloud-admin-search"><span>搜索会员</span><input type="search" placeholder="邮箱、套餐或状态" aria-label="搜索会员" /></label>
              <span className="cloud-admin-count">4 个会员</span>
            </div>
            {tenants.map((t) => {
              return (
                <div className="cloud-list-row" key={t.id}>
                  <div>
                    <strong>{t.email}</strong>
                    <small>
                      {tierLabel(t.tier)}（{t.tier === "legacy_pro" ? "历史 Pro" : tierSub(t.tier as Tier)}） · {t.email === "admin@example.com" ? "管理员不自动赠送" : t.email === "ming@example.com" ? "历史权益永久保留" : t.expiry ? `到期 ${fmtDate(t.expiry)}` : "无到期时间"}
                    </small>
                  </div>
                  <span className="tag">{tierLabel(t.tier as Tier)}</span>
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => notify(`演示：调整 ${t.email} 的套餐`)}>调整</button>
                </div>
              );
            })}
          </div>
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">批量赠送</p><h2>发放批次</h2><p>按批次标识幂等：同一批、同一租户只会发放一次；重跑不会重复增加时长。</p></div>
            </div>
            <div className="cloud-admin-form">
              <label>批次标识
                <input value={batchKey} onChange={(e) => setBatchKey(e.target.value)} placeholder="launch_gift_2026" />
              </label>
              <label>套餐
                <select value={grantTier} onChange={(e) => setGrantTier(e.target.value as Tier)}>
                  <option value="starter">Starter（轻享版）</option>
                  <option value="plus">Plus（个人版）</option>
                </select>
              </label>
              <label>时长（月）
                <input type="number" min={1} max={12} value={grantMonths} onChange={(e) => setGrantMonths(Number(e.target.value) || 1)} />
              </label>
              <button
                className="btn btn-primary btn-sm"
                type="button"
                onClick={() => {
                  onGrant(grantTier, grantMonths, `管理员发放：${TIER_LABEL[grantTier]} ${grantMonths} 个月`);
                  notify(`演示：已把 ${TIER_LABEL[grantTier]} ${grantMonths} 个月发放到当前账号`);
                }}
              >
                预览并发放
              </button>
            </div>
            <p className="membership-admin-note">首发赠送规则：上线前注册的老用户赠 1 个月 Plus（抵消免费档 10→1 收紧）；新注册用户赠 1 个月 Starter。管理员、已封禁、测试账号不参与。</p>
          </div>
        </section>
      )}

      {adminSection === "orders" && (
        <section id="cloud-admin-orders" role="tabpanel" aria-label="订单与对账">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">支付与对账</p><h2>待认领流水</h2><p>未匹配到订单的入账流水。关联到订单必须填原因，金额必须与订单应付完全一致。</p></div>
              <span className="cloud-admin-count">{unmatched.length} 笔待处理</span>
            </div>
            {unmatched.map((row) => (
              <div className="cloud-list-row membership-unmatched" key={row.id}>
                <div>
                  <strong>{yuan(row.amount)} · {row.reason}</strong>
                  <small>{fmtDateTime(now() - row.id * 3600_000)} · 流水 {row.trade_no} · 付款方 {row.other}</small>
                </div>
                <div className="membership-unmatched-actions">
                  <input
                    className="membership-inline-input"
                    placeholder="关联的订单号"
                    value={linkTarget}
                    onChange={(e) => setLinkTarget(e.target.value.toUpperCase())}
                    aria-label="关联订单号"
                  />
                  <button
                    className="btn btn-ghost btn-sm"
                    type="button"
                    onClick={() => {
                      if (!linkTarget.trim()) { notify("请填写目标订单号", "error"); return; }
                      setUnmatched((list) => list.filter((u) => u.id !== row.id));
                      setLinkTarget("");
                      notify(`演示：流水已关联到 ${linkTarget}`);
                    }}
                  >
                    关联订单
                  </button>
                  <button
                    className="btn btn-ghost btn-sm"
                    type="button"
                    onClick={() => {
                      setUnmatched((list) => list.filter((u) => u.id !== row.id));
                      notify("演示：已忽略并记录原因");
                    }}
                  >
                    忽略
                  </button>
                </div>
              </div>
            ))}
            {unmatched.length === 0 && <p className="cloud-center-empty">待认领流水已清空。</p>}
          </div>
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">订单</p><h2>最近订单</h2><p>搜索订单、查看渠道交易号与状态；已支付订单可登记人工退款（首版无 API 原路退款）。</p></div>
            </div>
            {state.orders.length === 0 ? (
              <p className="cloud-center-empty">还没有订单。用户下单后会出现在这里，并在云端中心订单记录里同步展示。</p>
            ) : (
              <div className="membership-table-wrap">
                <table className="membership-table">
                  <thead><tr><th>订单号</th><th>用户</th><th>套餐</th><th>实付</th><th>状态</th><th /></tr></thead>
                  <tbody>
                    {state.orders.map((o) => (
                      <tr key={o.order_no}>
                        <td><code>{o.order_no}</code></td>
                        <td>lin@example.com</td>
                        <td>{TIER_LABEL[o.tier]} · {monthsLabel(o.months)}</td>
                        <td>{yuan(o.pay)}</td>
                        <td><span className={"secondary-badge " + (o.status === "paid" ? "ok" : o.status === "pending" ? "warn" : "")}>{o.status === "paid" ? "已支付" : o.status === "pending" ? "待支付" : o.status === "cancelled" ? "已关闭" : o.status === "expired" ? "已过期" : "已退款"}</span></td>
                        <td><button className="btn btn-ghost btn-sm" type="button" onClick={() => notify(o.status === "paid" ? "演示：登记退款需二次确认" : "只有已支付订单可退款")}>登记退款</button></td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </section>
      )}

      {adminSection === "codes" && (
        <section id="cloud-admin-codes" role="tabpanel" aria-label="兑换码与赠送">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">兑换码</p><h2>生成兑换码</h2><p>按套餐和时长批量生成；原码只在生成时显示一次，之后只保留摘要。停用只影响未兑换的码。</p></div>
            </div>
            <div className="cloud-admin-form">
              <label>套餐
                <select value={codeTier} onChange={(e) => setCodeTier(e.target.value as Tier)}>
                  <option value="starter">Starter（轻享版）</option>
                  <option value="plus">Plus（个人版）</option>
                  <option value="pro">Pro（畅享版）</option>
                  <option value="max">Max（专业版）</option>
                </select>
              </label>
              <label>时长（月）
                <input type="number" min={1} max={12} value={codeMonths} onChange={(e) => setCodeMonths(Number(e.target.value) || 1)} />
              </label>
              <label>数量
                <input type="number" min={1} max={20} value={codeCount} onChange={(e) => setCodeCount(e.target.value)} />
              </label>
              <button className="btn btn-primary btn-sm" type="button" onClick={genCodes}>生成</button>
            </div>
            {generated.length > 0 && (
              <div className="membership-codes-box" role="status">
                <strong>刚生成的兑换码（只显示这一次）</strong>
                <div className="membership-code-grid">
                  {generated.map((c) => (
                    <code key={c}>{c}</code>
                  ))}
                </div>
                <p className="hint">请现在复制分发给用户。刷新后无法再次查看原码。</p>
              </div>
            )}
            <p className="membership-admin-note">用户侧入口在「云端中心 → 会员卡 → 兑换会员码」，先预览再确认；同一用户经兑换码累计获得时长不超过 365 天。</p>
          </div>
        </section>
      )}
    </div>
  );
}
