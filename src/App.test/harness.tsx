import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, vi } from "vitest";
import type {
  Account,
  AgentCloudAi,
  AgentSettingsPatch,
  AgentSettingsView,
  AgentTestResult,
  AdminBillingOrder,
  AdminMembershipCode,
  AdminUnmatchedTxn,
  AppConfig,
  AppCloudDashboard,
  BillingOrder,
  CheckinResult,
  CloudAdminOverview,
  CloudState,
  DailySite,
  MembershipNotice,
  MembershipNoticePage,
  MembershipPlan,
  MembershipStatus,
  ProbeReport,
  RunRecord,
  SiteCheckinTask,
  SiteConnection,
  SiteTemplate,
  Status,
  TaskConfig,
} from "../api";
import App from "../App";
import { defaultStepSettings } from "../zeppPlan";

// 直接 `export const x = vi.hoisted(...)` 会被 hoist 转换拒掉（hoisted 变量不能带 export）
const hoisted = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
  invoke: vi.fn(),
  openUrl: vi.fn(),
}));

export const mocks = hoisted;
vi.mock("@tauri-apps/api/core", () => ({ invoke: hoisted.invoke }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: hoisted.openUrl }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    hoisted.handlers.set(name, handler);
    return () => { hoisted.handlers.delete(name); };
  }),
}));

// jsdom 没有实现滚动：把绑定表单滚到眼前这一步在测试里省掉
Element.prototype.scrollIntoView = () => {};

export const tpl: SiteTemplate = {
  id: "agentrouter.daily-login",
  version: 1,
  label: "AgentRouter",
  origin: "https://agentrouter.org",
  action: { Relogin: {} },
  methods: [{ id: "github", label: "GitHub", verified: false }],
};

export const account: Account = { id: "acc-1", user: "13800001234", password: "", enabled: true };

export const zepp: TaskConfig = {
  id: "zepp-step",
  name: "刷步",
  enabled: true,
  cloud: false,
  schedule: { times: ["08:30"], weekdays: [1], jitter_mins: 0 },
  kind: "zepp-step",
  account_id: account.id,
  ...defaultStepSettings(),
  min_step: 100,
  max_step: 200,
  verify: true,
  auto_bind: true,
};

export const checkin: SiteCheckinTask = {
  id: "site-checkin",
  name: "AgentRouter 签到",
  enabled: true,
  cloud: false,
  schedule: { times: ["09:00"], weekdays: [1], jitter_mins: 0 },
  kind: "site-checkin",
  template: tpl.id,
  connection: "c1",
};

export const connection: SiteConnection = {
  id: "c1",
  template: tpl.id,
  login_method: "github",
  account_label: "ab***wxyz",
  auth_state: "ok",
  verification: { first_day: "2026-12-12", verified_day: "2026-12-13" },
  paused_tasks: [],
};

export function config(over: Partial<AppConfig> = {}): AppConfig {
  return {
    schema: 2,
    accounts: [account],
    tasks: [zepp],
    sleep_gap_secs: 15,
    autostart: true,
    site_connections: [],
    ...over,
  };
}

export function status(over: Partial<Status> = {}): Status {
  return {
    next_run: "明天 08:30",
    last: null,
    tasks: [],
    binding: null,
    running: null,
    unverified: [],
    config_notes: [],
    config_readonly: false,
    ...over,
  };
}

export const signed: CheckinResult = {
  site: "AgentRouter",
  template_id: tpl.id,
  template_version: 1,
  adapter_version: "p0",
  login_method: "github",
  account: "ab***wxyz",
  business_day: "2026-12-12",
  outcome: { code: "checked-in", receipt: "checked_in=true" },
  elapsed_ms: 1200,
};

export function cloudState(over: Partial<CloudState> = {}): CloudState {
  return {
    origin: "",
    default_origin: "https://timerbox.example.com",
    insecure: false,
    // 开发/测试环境没有官方服务器：默认按占位处理，与真实编译出的开发包一致
    default_is_placeholder: true,
    paired: false,
    logged_in: false,
    account_email: "",
    account_is_admin: false,
    email: "",
    device_name: "",
    device_id: 0,
    last_sync: 0,
    last_error: "",
    revoked_notice: "",
    cred_error: "",
    creds: [],
    ...over,
  };
}

export interface Backend {
  config: AppConfig;
  status: Status;
  templates: SiteTemplate[];
  probe: ProbeReport | null;
  probeError: string | null;
  configError?: string;
  logs?: RunRecord[];
  cloud?: CloudState;
  cloudError?: string;
  /** 开关「由云端执行」时后端给的原因：有值就拒绝 */
  cloudToggleError?: string;
  /** 「重新上传凭据」时后端给的原因：有值就拒绝 */
  cloudRetryError?: string;
  cloudDashboard?: AppCloudDashboard;
  cloudAdmin?: CloudAdminOverview;
  cloudAdminError?: string;
  /** 会员中心数据：不给就按「旧服务端、没有会员能力」返回空 */
  membershipPlans?: MembershipPlan[];
  membershipStatus?: MembershipStatus;
  membershipOrders?: BillingOrder[];
  membershipNotices?: MembershipNoticePage;
  /** 轮询订单状态时覆盖返回的状态（模拟扫码后到账/订单过期） */
  membershipOrderStatus?: string;
  /** 管理员：兑换码列表 / 订单 / 待认领流水 */
  adminCodes?: { codes: AdminMembershipCode[]; summary: { unused: number; used: number; disabled: number } };
  adminOrders?: AdminBillingOrder[];
  adminUnmatched?: AdminUnmatchedTxn[];
  /** AI 管家的设置视图；没给的部分按「没填密钥、没连接云端，只用本地规则」 */
  ai?: Partial<AgentSettingsView>;
  /** 已连接的云端提供的官方 AI 服务；不给就是没连接，或云端没启用 */
  aiCloud?: AgentCloudAi | null;
  /** 「测试连接」的结果；不给就是连接成功 */
  aiTest?: AgentTestResult;
  /** 保存密钥被后端拒绝时给的原因：有值就拒绝 */
  aiKeyError?: string;
  /** 保存 AI 设置被后端拒绝时给的原因：有值就拒绝 */
  aiPatchError?: string;
}

/** AI 管家设置的默认视图：没填密钥，也没连接云端，只用本地规则。 */
export function aiDefaults(): AgentSettingsView {
  return {
    preset: "agnes",
    baseUrl: "https://apihub.agnes-ai.com/v1",
    model: "agnes-3.0-flash",
    allowSend: true,
    toolMode: "native",
    timeoutSecs: 30,
    hasApiKey: false,
    source: "none",
    cloud: null,
    mode: "local",
    reason: "还没连接云端账号，当前只用本地规则；连接后模型自动可用，不用自己配置",
  };
}

function aiView(): AgentSettingsView {
  return withAiMode({ ...aiDefaults(), ...backend.ai });
}

/**
 * 与后端一致：先看允不允许发送，再看有没有自己的密钥，最后看连着的云端
 * 提不提供官方服务；都没有就只用本地规则，并说明原因。
 */
export function withAiMode(view: AgentSettingsView): AgentSettingsView {
  if (!view.allowSend) {
    return { ...view, source: "none", cloud: null, mode: "local", reason: "已关闭「允许发送任务描述」，当前只用本地规则" };
  }
  if (view.hasApiKey) return { ...view, source: "key", cloud: null, mode: "model", reason: "" };
  if (backend.aiCloud) {
    return { ...view, source: "cloud", cloud: backend.aiCloud, mode: "model", reason: "" };
  }
  return { ...view, source: "none", cloud: null, mode: "local", reason: aiDefaults().reason };
}

/** 假后端手里的东西。测试改它，就相当于后端那边的状态变了。 */
export let backend: Backend;

/** 整块换掉假后端（个别测试要换一份完全不同的初始状态） */
export function resetBackend(next: Backend) {
  backend = next;
}

export let host: HTMLDivElement;
export let root: Root;

/** 等挂着的 promise 都落定。只让出微任务，真计时器假计时器下都能用。 */
export async function settle() {
  for (let i = 0; i < 6; i++) {
    await act(async () => { await Promise.resolve(); });
  }
}

export async function mount() {
  await act(async () => { root.render(<App />); });
  await settle();
}

export async function emit(name: string, payload: unknown) {
  const handler = mocks.handlers.get(name);
  expect(handler, `没有订阅事件：${name}`).toBeDefined();
  await act(async () => { handler!({ payload }); });
  await settle();
}

export function button(text: string): HTMLButtonElement | undefined {
  return [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
}

export async function press(target: HTMLButtonElement | undefined | null, what: string) {
  expect(target, `找不到按钮：${what}`).toBeDefined();
  await act(async () => { target!.click(); });
  await settle();
}

export async function click(text: string) {
  await press(button(text), text);
}

export function input(selector: string): HTMLInputElement {
  const found = host.querySelector<HTMLInputElement>(selector);
  expect(found, `找不到输入框：${selector}`).not.toBeNull();
  return found!;
}

/** 像用户那样往输入框里打字：走 React 监听的 input 事件 */
export async function type(field: HTMLInputElement, value: string) {
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export function toast(): string | null {
  return host.querySelector(".toast")?.textContent ?? null;
}

export function calls(name: string) {
  return mocks.invoke.mock.calls.filter(([n]) => n === name);
}

/** 一次命令调用的参数 */
export function argsOf(name: string, index = 0): Record<string, unknown> {
  const call = calls(name)[index];
  expect(call, `后端没有收到命令：${name}`).toBeDefined();
  return call[1] as Record<string, unknown>;
}

/** 假后端对每条命令的回答 */
export async function answer(name: string, args: Record<string, unknown>): Promise<unknown> {
  switch (name) {
    case "get_config":
      if (backend.configError) throw backend.configError;
      return JSON.parse(JSON.stringify(backend.config));
    case "get_status":
      return JSON.parse(JSON.stringify(backend.status));
    case "get_update_state":
      return {
        phase: "idle",
        info: null,
        downloaded: 0,
        total: 0,
        cached: false,
        error: null,
        errorKind: null,
      };
    case "get_logs":
      return JSON.parse(JSON.stringify(backend.logs ?? []));
    case "list_checkin_templates":
      return backend.templates;
    case "probe_site":
      if (backend.probeError) throw backend.probeError;
      return backend.probe;
    case "add_checkin_site":
      backend.templates = [
        ...backend.templates.filter((t) => t.id !== (args.template as SiteTemplate).id),
        args.template as SiteTemplate,
      ];
      return null;
    case "acknowledge_checkin":
      backend.status = { ...backend.status, unverified: [] };
      return true;
    case "preview_checkin":
      return "今日尚未签到，未提交";
    case "bind_daily": {
      const id = "daily-" + backend.config.tasks.length;
      const known = ["agentrouter", "agentrouter-claim", "xingchi"];
      backend.config.tasks.push({ id, kind: "daily-checkin", site: known.includes(String(args.site)) ? (args.site as DailySite) : "workbuddy", name: String(args.alias), enabled: true, cloud: false, schedule: checkin.schedule });
      return id;
    }
    // 账号密码绑定：后端登录换凭据后落盘，这里只造出任务
    case "bind_daily_login": {
      const id = "daily-" + backend.config.tasks.length;
      const known = ["agentrouter", "agentrouter-claim"];
      const site: DailySite = known.includes(String(args.site)) ? (args.site as DailySite) : "workbuddy";
      backend.config.tasks.push({ id, kind: "daily-checkin", site, name: String(args.alias), enabled: true, cloud: false, schedule: checkin.schedule });
      return id;
    }
    // 星驰授权：贴续期令牌，后端续出双令牌后落盘
    case "bind_xingchi_login": {
      const id = "daily-" + backend.config.tasks.length;
      backend.config.tasks.push({ id, kind: "daily-checkin", site: "xingchi", name: String(args.alias), enabled: true, cloud: false, schedule: checkin.schedule });
      return id;
    }
    // 星驰应用内授权窗口：起会话 → 轮询 → 落盘，这里模拟一次即成的登录
    case "start_xingchi_login":
      return { state: "xc-1" };
    case "poll_xingchi_login":
      return { status: "ready", login: "xc@example.org", expires_at: 0 };
    case "commit_xingchi_login": {
      const id = "daily-" + backend.config.tasks.length;
      const plan = args.plan as { name?: string; schedule?: TaskConfig["schedule"] } | undefined;
      backend.config.tasks.push({ id, kind: "daily-checkin", site: "xingchi", name: plan?.name ?? String(args.alias), enabled: true, cloud: false, schedule: plan?.schedule ?? checkin.schedule });
      return id;
    }
    case "cancel_xingchi_login":
      return null;
    // MiniMax Code 设备授权：起会话 → 轮询 → 落盘，这里模拟一次即成的授权
    case "start_minimax_login":
      return { state: "mm-1", user_code: "ABCD12", url: "https://account.minimax.cn/oauth2/device/verify?user_code=ABCD12", interval: 1, expires_in: 300 };
    case "poll_minimax_login":
      return { status: "ready", login: "mm@example.org", expires_at: 0 };
    case "commit_minimax_login": {
      const id = "daily-" + backend.config.tasks.length;
      const plan = args.plan as { name?: string; schedule?: TaskConfig["schedule"] } | undefined;
      backend.config.tasks.push({ id, kind: "daily-checkin", site: "minimax", name: plan?.name ?? String(args.alias), enabled: true, cloud: false, schedule: plan?.schedule ?? checkin.schedule });
      return id;
    }
    case "cancel_minimax_login":
      return null;
    case "open_minimax_url":
      return null;
    case "open_workbuddy":
      return null;
    // WorkBuddy 官方登录：申请会话 → 轮询 → 落盘。这里模拟一次即成的登录。
    case "start_workbuddy_login":
      return { site: args.site, url: "https://www.workbuddy.ai/login?platform=workbuddy-ai&state=st-1", state: "st-1" };
    case "poll_workbuddy_login":
      return { status: "ready", name: "测试账号", email: "t@example.org", account_type: "personal", expires_at: 0 };
    case "commit_workbuddy_login": {
      const id = "daily-" + backend.config.tasks.length;
      const site = args.site === "workbuddy-ai" ? "workbuddy-ai" : "workbuddy";
      const plan = args.plan as { name?: string; schedule?: TaskConfig["schedule"] } | undefined;
      backend.config.tasks.push({ id, kind: "daily-checkin", site, name: plan?.name ?? String(args.alias), enabled: true, cloud: false, schedule: plan?.schedule ?? checkin.schedule });
      return id;
    }
    case "workbuddy_login_state":
      return 7;
    case "get_log_path":
      return "/tmp/timerbox.log";
    case "add_manual_checkin":
      backend.config.tasks.push({
        id: "manual-1", kind: "manual-checkin", name: "签到提醒", site: String(args.site),
        enabled: true, cloud: false, schedule: checkin.schedule,
      });
      return "manual-1";
    case "confirm_manual_checkin": {
      const task = backend.config.tasks.find((t) => t.id === args.taskId);
      if (task?.kind === "manual-checkin") task.confirmed_day = String(args.day);
      return null;
    }
    case "add_checkin_task":
      return "site-checkin";
    case "get_cloud_state":
      return JSON.parse(JSON.stringify(backend.cloud ?? cloudState()));
    case "cloud_register_code":
      return "验证码已发送，10 分钟内有效。没收到请检查垃圾邮件；如果这个邮箱已经注册过，不会收到验证码，请直接登录或找回密码。";
    case "cloud_password_reset_code":
      return "如果这个邮箱已注册，验证码已经发出，10 分钟内有效。没收到请检查垃圾邮件。";
    case "cloud_password_reset":
      backend.cloud = cloudState({
        logged_in: true,
        account_email: String(args.email),
        paired: true,
        email: String(args.email),
        device_name: "测试机",
        device_id: 1,
      });
      return JSON.parse(JSON.stringify(backend.cloud));
    case "cloud_register":
      backend.cloud = cloudState({
        logged_in: true,
        account_email: String(args.email),
        paired: true,
        email: String(args.email),
        device_name: "测试机",
        device_id: 1,
      });
      return JSON.parse(JSON.stringify(backend.cloud));
    case "cloud_login":
      backend.cloud = cloudState({
        logged_in: true,
        account_email: String(args.email),
        paired: true,
        email: String(args.email),
        device_name: "测试机",
        device_id: 1,
      });
      return JSON.parse(JSON.stringify(backend.cloud));
    case "cloud_connect_device":
      backend.cloud = {
        ...(backend.cloud ?? cloudState()),
        paired: true,
        device_name: "测试机",
        device_id: 1,
      };
      return JSON.parse(JSON.stringify(backend.cloud));
    case "cloud_logout":
      backend.cloud = { ...(backend.cloud ?? cloudState()), logged_in: false };
      return JSON.parse(JSON.stringify(backend.cloud));
    case "get_app_cloud_dashboard":
      return backend.cloudDashboard ?? {
        email: backend.cloud?.account_email ?? "a@example.com",
        is_admin: backend.cloud?.account_is_admin ?? false,
        tasks: [],
        devices: [],
        runs: [],
        jobs: [],
      };
    case "get_cloud_admin_overview":
      if (backend.cloudAdminError) throw backend.cloudAdminError;
      return JSON.parse(JSON.stringify(backend.cloudAdmin ?? {
        registration: "invite",
        smtp_configured: false,
        key_version: 1,
        tenants: [
          { id: 1, email: "admin@example.com", is_admin: true, status: "active", created_at: 1_700_000_000 },
          { id: 2, email: "user@example.com", is_admin: false, status: "active", created_at: 1_700_000_100 },
        ],
        sites: [],
        audit: [],
      }));
    case "create_cloud_invite":
      return { code: "INVITE88", url: "http://127.0.0.1/join?code=INVITE88", expires_in_days: 7 };
    case "set_cloud_tenant_status": {
      const data = backend.cloudAdmin;
      if (data) {
        backend.cloudAdmin = {
          ...data,
          tenants: data.tenants.map((t) =>
            t.id === args.tenantId ? { ...t, status: String(args.status) } : t,
          ),
        };
      }
      return null;
    }
    case "set_cloud_registration": {
      const data = backend.cloudAdmin;
      if (data) backend.cloudAdmin = { ...data, registration: String(args.mode) };
      return null;
    }
    case "set_cloud_site_limit": {
      const data = backend.cloudAdmin;
      if (data) {
        const site = String(args.site).trim().toLowerCase();
        const cap = args.dailyCap == null ? 200 : Number(args.dailyCap);
        const existing = data.sites.some((s) => s.site === site);
        backend.cloudAdmin = {
          ...data,
          sites: existing
            ? data.sites.map((s) =>
                s.site === site ? { ...s, daily_cap: cap, status: String(args.status) } : s,
              )
            : [
                ...data.sites,
                { site, daily_cap: cap, status: String(args.status), used_today: 0 },
              ],
        };
      }
      return null;
    }
    case "rotate_cloud_keys": {
      const data = backend.cloudAdmin;
      if (data) {
        const next = data.key_version + 1;
        backend.cloudAdmin = { ...data, key_version: next };
        return { rotated: 0, key_version: next };
      }
      return { rotated: 0, key_version: 2 };
    }
    case "set_cloud_user_password":
      return args.mode === "reset" ? "Temp-9f3k2" : null;
    case "change_cloud_admin_password":
      backend.cloud = {
        ...(backend.cloud ?? cloudState()),
        logged_in: false,
        account_email: "",
        account_is_admin: false,
      };
      return JSON.parse(JSON.stringify(backend.cloud));
    // ---------- 会员中心 ----------
    case "get_membership_plans":
      return JSON.parse(JSON.stringify(backend.membershipPlans ?? []));
    case "get_membership_status":
      if (!backend.membershipStatus) throw "当前云端版本尚未提供会员接口";
      return JSON.parse(JSON.stringify(backend.membershipStatus));
    case "create_membership_order": {
      const plans = backend.membershipPlans ?? [];
      const plan = plans.find((p) => p.tier === args.tier);
      const months = Number(args.months);
      const period = plan?.periods.find((x) => x.months === months);
      const list = period?.price_cents ?? plan?.monthly_price_cents ?? 0;
      const first = period?.first_price_cents ?? null;
      const price = first ?? list;
      const now = Math.floor(Date.now() / 1000);
      const order: BillingOrder = {
        order_no: "TB" + String((backend.membershipOrders?.length ?? 0) + 1).padStart(6, "0"),
        tier: String(args.tier),
        tier_name: plan?.name ?? String(args.tier),
        tier_subtitle: plan?.subtitle ?? "",
        months,
        channel: "alipay",
        list_price_cents: list,
        pay_cents: price + 7,
        price_kind: first != null ? "first" : "regular",
        status: "pending",
        created_at: now,
        expires_at: now + 900,
        paid_at: null,
        remaining_seconds: 900,
      };
      backend.membershipOrders = [order, ...(backend.membershipOrders ?? [])];
      return JSON.parse(JSON.stringify(order));
    }
    case "list_membership_orders":
      return JSON.parse(JSON.stringify(backend.membershipOrders ?? []));
    case "get_membership_order": {
      const found = (backend.membershipOrders ?? []).find((o) => o.order_no === args.orderNo);
      if (!found) throw "订单不存在";
      return JSON.parse(JSON.stringify({ ...found, status: backend.membershipOrderStatus ?? found.status }));
    }
    case "cancel_membership_order": {
      backend.membershipOrders = (backend.membershipOrders ?? []).map((o) =>
        o.order_no === args.orderNo ? { ...o, status: "cancelled" } : o,
      );
      return null;
    }
    case "preview_redeem_code":
      return {
        tier: "plus",
        name: "Plus",
        subtitle: "个人版",
        months: 1,
        days: 0,
        add_days: 30,
        current_period_end: null,
        new_period_end: 1_800_000_000,
        already_redeemed: false,
      };
    case "redeem_membership_code":
      backend.membershipNotices = {
        notices: [
          {
            id: 99,
            kind: "membership",
            title: "兑换码已到账：Plus 个人版",
            body: "增加 1 个月，新的到期时间 2027-01-15 00:00。",
            created_at: 1_700_000_500,
            read_at: null,
          },
          ...(backend.membershipNotices?.notices ?? []),
        ],
        unread: (backend.membershipNotices?.unread ?? 0) + 1,
      };
      return {
        tier: "plus",
        name: "Plus",
        subtitle: "个人版",
        months: 1,
        days: 0,
        add_days: 30,
        current_period_end: null,
        new_period_end: 1_800_000_000,
        already_redeemed: false,
      };
    case "list_membership_notices":
      return JSON.parse(JSON.stringify(backend.membershipNotices ?? { notices: [], unread: 0 }));
    case "mark_membership_notice_read": {
      const page = backend.membershipNotices ?? { notices: [], unread: 0 };
      let changed = false;
      const notices = page.notices.map((n) => {
        if (n.id === args.id && n.read_at == null) {
          changed = true;
          return { ...n, read_at: 1_700_001_000 };
        }
        return n;
      });
      const unread = notices.filter((n) => n.read_at == null).length;
      backend.membershipNotices = { notices, unread };
      return { ok: true, changed, unread };
    }
    case "mark_all_membership_notices_read": {
      const page = backend.membershipNotices ?? { notices: [], unread: 0 };
      const changed = page.notices.some((n) => n.read_at == null);
      const notices: MembershipNotice[] = page.notices.map((n) => (n.read_at == null ? { ...n, read_at: 1_700_001_000 } : n));
      backend.membershipNotices = { notices, unread: 0 };
      if (backend.cloudDashboard) backend.cloudDashboard = { ...backend.cloudDashboard, unread_notices: 0 };
      return { ok: true, changed, unread: 0 };
    }
    // ---------- 管理员会员运营 ----------
    case "admin_create_membership_codes": {
      const count = Number(args.count) || 1;
      const codes = Array.from({ length: count }, (_, i) => "CODE" + String(i + 1).padStart(6, "0"));
      return { codes, count };
    }
    case "admin_list_membership_codes":
      return JSON.parse(JSON.stringify(backend.adminCodes ?? { codes: [], summary: { unused: 0, used: 0, disabled: 0 } }));
    case "admin_disable_membership_code":
      return { ok: true, disabled: 1 };
    case "admin_grant_membership_batch": {
      const ids = (args.tenantIds as number[]) ?? [];
      return { ok: true, granted: ids.length, skipped: 0 };
    }
    case "admin_run_launch_gift":
      return {
        cutoff: 1_700_000_000,
        eligible: args.dryRun ? [2, 3] : [],
        already_granted: 0,
        granted: args.dryRun ? 0 : 2,
        skipped: 0,
        dry_run: Boolean(args.dryRun),
      };
    case "admin_set_membership_enabled":
      if (backend.cloudAdmin) backend.cloudAdmin = { ...backend.cloudAdmin, membership_enabled: Boolean(args.enabled) };
      return { ok: true, membership_enabled: Boolean(args.enabled) };
    case "admin_list_billing_orders":
      return { orders: JSON.parse(JSON.stringify(backend.adminOrders ?? [])) };
    case "admin_list_unmatched":
      return { unmatched: JSON.parse(JSON.stringify(backend.adminUnmatched ?? [])) };
    case "admin_link_unmatched":
      return { ok: true };
    case "admin_ignore_unmatched":
      return { ok: true };
    case "admin_record_refund":
      return { ok: true, refund_no: "RFTEST0001" };
    case "trigger_cloud_task":
      return { status: "queued" };
    case "trigger_remote_cloud_task":
      return { status: "queued" };
    case "set_cloud_origin":
      backend.cloud = { ...(backend.cloud ?? cloudState()), origin: String(args.origin) };
      return JSON.parse(JSON.stringify(backend.cloud));
    case "test_cloud":
      if (backend.cloudError) throw backend.cloudError;
      return {
        service: "timerbox-cloud",
        version: "0.1.0",
        api_version: 1,
        snapshot_schema: 2,
        registration: "invite",
      };
    case "pair_device":
      backend.cloud = cloudState({
        origin: String(args.origin),
        paired: true,
        email: "a@example.com",
        device_name: "测试机",
        device_id: 1,
        last_sync: 1_700_000_000,
      });
      return JSON.parse(JSON.stringify(backend.cloud));
    case "unpair_device":
      backend.cloud = cloudState({ origin: (backend.cloud ?? cloudState()).origin });
      return JSON.parse(JSON.stringify(backend.cloud));
    case "sync_now":
      backend.cloud = {
        ...(backend.cloud ?? cloudState()),
        last_sync: 1_700_000_100,
        last_error: "",
      };
      return JSON.parse(JSON.stringify(backend.cloud));
    case "remove_task":
      backend.config = {
        ...backend.config,
        tasks: backend.config.tasks.filter((t) => t.id !== args.taskId),
      };
      return null;
    case "add_account":
      backend.config = {
        ...backend.config,
        accounts: [
          ...backend.config.accounts,
          { id: "acc-" + (backend.config.accounts.length + 1), user: String(args.user), password: "", enabled: true },
        ],
      };
      return null;
    case "add_zepp_tasks": {
      const plan = args.plan as { schedule: TaskConfig["schedule"]; account_ids: string[]; zepp?: Partial<ReturnType<typeof defaultStepSettings>> };
      const base = backend.config.tasks.length;
      const ids = plan.account_ids.map((account_id, index) => {
        const id = "zepp-step-" + (base + index + 1);
        backend.config.tasks.push({ id, kind: "zepp-step", name: String(args.name), enabled: true, cloud: false, schedule: plan.schedule, account_id, ...defaultStepSettings(), ...(plan.zepp ?? {}) });
        return id;
      });
      return ids;
    }
    case "remove_account":
      backend.config = {
        ...backend.config,
        accounts: backend.config.accounts.filter((a) => a.user !== args.user),
      };
      return null;
    case "clear_logs":
      backend.logs = [];
      backend.status = { ...backend.status, last: null };
      return null;
    case "set_task_cloud":
      if (backend.cloudToggleError) throw backend.cloudToggleError;
      backend.config = {
        ...backend.config,
        tasks: backend.config.tasks.map((t) =>
          t.id === args.id ? { ...t, cloud: Boolean(args.enabled) } : t,
        ),
      };
      return null;
    case "retry_cloud_credentials":
      if (backend.cloudRetryError) throw backend.cloudRetryError;
      // 上传成功：问题清掉，云端记的账号换成「本地当前用的那个」
      backend.cloud = {
        ...(backend.cloud ?? cloudState()),
        cred_error: "",
        creds: (backend.cloud?.creds ?? []).map((c) => ({ ...c, label: c.current })),
      };
      return JSON.parse(JSON.stringify(backend.cloud));
    case "zepp_min_gap_block":
      return null;
    case "zepp_list_devices":
      return [];
    case "run_task":
      return null;
    // ---------- AI 管家 ----------
    case "agent_get_settings":
      return aiView();
    case "agent_update_settings": {
      if (backend.aiPatchError) throw backend.aiPatchError;
      const patch = args.patch as AgentSettingsPatch;
      const next = { ...aiView(), ...patch };
      // 与后端一致：切回内置预设时地址和模型名跟着回去
      if (patch.preset === "agnes") {
        next.baseUrl = aiDefaults().baseUrl;
        next.model = aiDefaults().model;
      }
      backend.ai = withAiMode(next);
      return { ...backend.ai };
    }
    case "agent_set_api_key":
      if (backend.aiKeyError) throw backend.aiKeyError;
      // 密钥不进假后端的状态：视图里只有「配置过没有」
      backend.ai = withAiMode({ ...aiView(), hasApiKey: true });
      return { ...backend.ai };
    case "agent_clear_api_key":
      backend.ai = withAiMode({ ...aiView(), hasApiKey: false });
      return { ...backend.ai };
    case "agent_test_connection": {
      const view = aiView();
      const result: AgentTestResult = backend.aiTest ?? {
        ok: true,
        latencyMs: 812,
        // 官方服务用的是云端那边的模型名
        model: view.cloud?.model ?? view.model,
        toolMode: "native",
        message: view.source === "cloud" ? "连接成功。经云端账号转发，不需要自己配置密钥。" : "连接成功。",
      };
      if (result.ok && result.toolMode) backend.ai = { ...view, toolMode: result.toolMode };
      return result;
    }
    default:
      return null;
  }
}

/** 每个测试文件开头调一次：装上 React 的 act 环境、重置假后端、挂载点 */
export function setupAppTest() {
  beforeEach(() => {
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    HTMLDialogElement.prototype.showModal = function () { this.setAttribute("open", ""); };
    HTMLDialogElement.prototype.close = function () { this.removeAttribute("open"); };
    localStorage.clear();
    resetBackend({
      config: config(),
      status: status(),
      templates: [tpl],
      probe: null,
      probeError: null,
      logs: [],
    });
    mocks.invoke.mockReset().mockImplementation(answer);
    host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
  });

  afterEach(async () => {
    vi.useRealTimers();
    await act(async () => { root.unmount(); });
    host.remove();
    mocks.handlers.clear();
  });
}
