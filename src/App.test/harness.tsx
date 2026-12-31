import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, vi } from "vitest";
import type {
  Account,
  AgentCloudAi,
  AgentPlan,
  AgentSettingsPatch,
  AgentSettingsView,
  AgentTestResult,
  AgentTurn,
  AdminBillingOrder,
  AdminCodeBatchDetail,
  AdminMembershipCode,
  AdminMembershipCodeBatch,
  AdminShadowDiffSummary,
  AdminUnmatchedTxn,
  AppConfig,
  AppCloudDashboard,
  BillingOrder,
  CheckinResult,
  CloudAdminOverview,
  CloudQuotaError, CloudState,
  DailySite,
  MembershipNotice,
  MembershipDowngrade, MembershipNoticePage,
  MembershipPlan,
  MembershipStatus,
  ProbeReport,
  RunRecord,
  SiteCheckinTask,
  SiteConnection,
  SiteTemplate,
  Status,
  TaskConfig,
  AdminBillingAppeal,
  BillingAppeal,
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
    pending_checkins: [],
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

function referralDefault(): import("../api").ReferralSummary {
  return {
    enabled: true,
    eligible: true,
    reason: "",
    flagged: false,
    flag_reason: "",
    appealed_at: 0,
    appeal_note: "",
    code: null,
    link: null,
    rule: { version: "v1", tier: "starter", tier_name: "Starter", days: 7, monthly_limit: 5, month_timezone: "Asia/Shanghai" },
    stats: { invited: 0, pending: 0, achieved: 0, rewarded: 0, rewarded_this_month: 0, remaining_this_month: 5, total_reward_days: 0 },
    relations: [],
    month_start: 1_799_000_000,
    month_end: 1_801_000_000,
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
  /** 切云端前预检套餐名额：非空表示超额，返回结构化配额错误 */
  cloudQuota?: CloudQuotaError | null;
  /** 「重新上传凭据」时后端给的原因：有值就拒绝 */
  cloudRetryError?: string;
  cloudDashboard?: AppCloudDashboard;
  cloudAdmin?: CloudAdminOverview;
  cloudAdminError?: string;
  /** 会员中心数据：不给就按「旧服务端、没有会员能力」返回空 */
  membershipPlans?: MembershipPlan[];
  membershipStatus?: MembershipStatus;
  membershipDowngrade?: MembershipDowngrade | null;
  membershipOrders?: BillingOrder[];
  membershipNotices?: MembershipNoticePage;
  /** 兑换预览/兑换结果覆盖（如排队待生效区间） */
  redeemPreview?: Partial<import("../api").RedeemPreview>;
  /** 轮询订单状态时覆盖返回的状态（模拟扫码后到账/订单过期） */
  membershipOrderStatus?: string;
  /** 误付认领扫描返回的候选流水（P1） */
  membershipClaimCandidates?: import("../api").ClaimCandidate[];
  /** 管理员：兑换码列表 / 订单 / 待认领流水 */
  adminCodes?: { codes: AdminMembershipCode[]; summary: { unused: number; used: number; disabled: number } };
  adminCodeBatches?: AdminMembershipCodeBatch[];
  adminCodeBatchDetail?: Record<number, AdminCodeBatchDetail>;
  adminShadowDiffs?: AdminShadowDiffSummary;
  adminOrders?: AdminBillingOrder[];
  adminRefunds?: import("../api").AdminRefund[];
  adminOpsTasks?: import("../api").AdminOpsTask[];
  adminBillingMetrics?: import("../api").BillingOpsMetrics;
  adminDailyClose?: import("../api").AdminDailyClose[];
  referralSummary?: import("../api").ReferralSummary;
  adminReferrals?: import("../api").AdminReferralOverview;
  incidents?: import("../api").ServiceIncidentOverview;
  incidentDetail?: Record<number, import("../api").ServiceIncidentBatchDetail>;
  incidentCandidates?: import("../api").ServiceIncidentCandidates;
  myCompensations?: import("../api").MyCompensation[];
  membershipHistory?: import("../api").MembershipEvent[];
  /** 注册时云端附带的注册赠礼（方案 §3.8）；不给按未赠送处理 */
  registerGift?: import("../api").RegisterGift | null;
  /** `/api/meta` 的覆盖字段（如 membership_enabled） */
  cloudMeta?: Partial<import("../api").CloudMeta>;
  adminAppeals?: AdminBillingAppeal[];
  appeals?: BillingAppeal[];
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
  /** AI 管家一轮对话的返回；不给就是本地规则回一条带结果卡的答复 */
  aiTurn?: AgentTurn;
  /** 覆盖 agent_send：传一个还没落定的 promise，模拟「正在理解」时推送过程事件 */
  aiSend?: Promise<AgentTurn>;
  /** agent_send 失败时给的原因：有值就抛错 */
  aiSendError?: string;
  /** 确认执行返回的一轮；不给就是成功 */
  aiConfirmTurn?: AgentTurn;
  /** 覆盖 agent_confirm：传一个还没落定的 promise，模拟「执行中」时的面板状态 */
  aiConfirm?: Promise<AgentTurn>;
  /** 确认执行失败时给的原因：有值就抛错 */
  aiConfirmError?: string;
  /** 计划卡重新校验后的计划；不给就原样回传传入的参数 */
  aiPreview?: AgentPlan;
}

/** AI 管家设置的默认视图：没填密钥，也没连接云端，只用本地规则。 */
export function aiDefaults(): AgentSettingsView {
  return {
    preset: "agnes",
    baseUrl: "https://apihub.agnes-ai.cn/v1",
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
  return [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text ||
    (b.matches(".settings-directory-item, .create-types button") && b.getAttribute("aria-label") === text));
}

export async function press(target: HTMLButtonElement | undefined | null, what: string) {
  expect(target, `找不到按钮：${what}`).toBeDefined();
  await act(async () => { target!.click(); });
  await settle();
}

export async function click(text: string) {
  await press(button(text), text);
}

export async function selectSoftware(kind: "zepp-step"|"manual-checkin"|"site-checkin"|"daily-checkin", id?:string) {
  if (kind === "manual-checkin") await press([...host.querySelectorAll<HTMLButtonElement>("button")]
    .find(b => !b.closest("[hidden]") && b.textContent?.trim() === "手动提醒"), "手动提醒");
  const selector='.ed-grid:not(.recent) .ed-tile[data-kind="'+kind+'"]'+(id?'[value="'+id+'"]':'');
  await press(host.querySelector(selector),id??kind);
}

export async function chooseCreateSite(id: string) {
  await press(host.querySelector(".create-selection"), "选择站点或平台");
  await press(host.querySelector('.create-options button[value="' + id + '"]'), id);
}

export function input(selector: string): HTMLInputElement {
  const found = host.querySelector<HTMLInputElement>(selector);
  expect(found, `找不到输入框：${selector}`).not.toBeNull();
  return found!;
}

/** 像用户那样往输入框里打字：走 React 监听的 input 事件 */
export async function type(field: HTMLInputElement, value: string) {
  const set = Object.getOwnPropertyDescriptor(field instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, "value")!.set!;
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
      return { days_left: 7, receipt_account_key: null };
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
      return JSON.parse(JSON.stringify({ ...backend.cloud, register_gift: backend.registerGift ?? undefined }));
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
    case "ack_app_cloud_issues": {
      const items = (args.items ?? []) as { kind: "run" | "job"; id: string }[];
      const dash = backend.cloudDashboard;
      if (dash) {
        const ackedAt = Math.floor(Date.now() / 1000);
        const hit = (kind: "run" | "job", id: string) => items.some((item) => item.kind === kind && item.id === id);
        backend.cloudDashboard = {
          ...dash,
          runs: dash.runs.map((run) => (hit("run", run.id) ? { ...run, acked_at: run.acked_at ?? ackedAt } : run)),
          jobs: dash.jobs.map((job) => (hit("job", job.id) ? { ...job, acked_at: job.acked_at ?? ackedAt } : job)),
        };
      }
      return { acked: items.length };
    }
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
    case "scan_membership_order_claims": {
      return JSON.parse(
        JSON.stringify({
          order_no: args.orderNo,
          candidates: backend.membershipClaimCandidates ?? [],
        }),
      );
    }
    case "claim_membership_order_payment": {
      const found = (backend.membershipOrders ?? []).find((o) => o.order_no === args.orderNo);
      if (!found) throw "订单不存在";
      const cand = (backend.membershipClaimCandidates ?? []).find(
        (c) => c.candidate_id === args.candidateId,
      );
      if (!cand) throw "未找到该候选的待认领流水";
      if (String(args.tradeNo ?? "").trim().length < 8) throw "交易号至少填写后 8 位";
      const now = Math.floor(Date.now() / 1000);
      const remaining = found.pay_cents - cand.amount_cents;
      const updated: BillingOrder =
        remaining > 0
          ? {
              ...found,
              status: "partial",
              paid_cents: cand.amount_cents,
              remaining_cents: remaining,
              topup_cents: remaining + 3,
              topup_issued_at: now,
              topup_expires_at: now + 600,
              topup_remaining_seconds: 600,
              claim_count: 1,
              claim_window_ends_at: found.created_at + 3600,
            }
          : {
              ...found,
              status: "paid",
              paid_cents: cand.amount_cents,
              remaining_cents: 0,
              overpay_cents: Math.max(0, -remaining),
              paid_at: now,
              claim_count: 1,
            };
      backend.membershipOrders = (backend.membershipOrders ?? []).map((o) =>
        o.order_no === args.orderNo ? updated : o,
      );
      return JSON.parse(JSON.stringify(updated));
    }
    case "refresh_membership_topup": {
      const found = (backend.membershipOrders ?? []).find((o) => o.order_no === args.orderNo);
      if (!found) throw "订单不存在";
      const now = Math.floor(Date.now() / 1000);
      const updated: BillingOrder = {
        ...found,
        topup_cents: (found.topup_cents ?? 0) + 1,
        topup_issued_at: now,
        topup_expires_at: now + 600,
        topup_remaining_seconds: 600,
      };
      backend.membershipOrders = (backend.membershipOrders ?? []).map((o) =>
        o.order_no === args.orderNo ? updated : o,
      );
      return JSON.parse(JSON.stringify(updated));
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
        start_at: 0,
        new_period_end: 1_800_000_000,
        pending_periods: [],
        already_redeemed: false,
        ...(backend.redeemPreview ?? {}),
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
        start_at: 0,
        new_period_end: 1_800_000_000,
        pending_periods: [],
        already_redeemed: false,
        ...(backend.redeemPreview ?? {}),
      };
    case "get_membership_downgrade":
      if (backend.membershipDowngrade === undefined) throw "当前云端版本尚未提供会员接口";
      return JSON.parse(JSON.stringify(backend.membershipDowngrade));
    case "set_membership_keep": {
      const ids = Array.isArray(args.localIds) ? (args.localIds as string[]) : [];
      const cur = backend.membershipDowngrade;
      if (!cur) throw "当前云端版本尚未提供会员接口";
      const limit = cur.limit_tasks;
      const tasks = cur.tasks.map((t) => ({ ...t, keep: ids.includes(t.local_id), paused: !ids.includes(t.local_id) }));
      const keptSet = new Set(ids.slice(0, Math.max(0, limit)));
      const next = {
        ...cur,
        tasks: tasks.map((t) => ({ ...t, paused: !keptSet.has(t.local_id), kept: keptSet.has(t.local_id) })),
        paused_now: tasks.filter((t) => !keptSet.has(t.local_id)).length,
      };
      backend.membershipDowngrade = next;
      return { ok: true, kept: keptSet.size, paused: next.paused_now, state: JSON.parse(JSON.stringify(next)) };
    }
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
    case "get_membership_history":
      return { items: JSON.parse(JSON.stringify(backend.membershipHistory ?? [])) };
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
    case "admin_create_code_batch": {
      const count = Number(args.count) || 1;
      const codes = Array.from({ length: count }, (_, i) => "BATCH" + String(i + 1).padStart(5, "0"));
      const batchId = (backend.adminCodeBatches?.length ?? 0) + 1;
      const batch = {
        id: batchId,
        batch_key: "CB" + String(batchId).padStart(6, "0"),
        tier: String(args.tier ?? "plus"),
        tier_name: String(args.tier ?? "plus") === "max" ? "Max" : "Plus",
        days: Number(args.days) || 0,
        months: Number(args.months) || 1,
        total_count: count,
        expires_at: Number(args.expiresAt) || 0,
        note: String(args.note ?? ""),
        allowed_tenant_id: args.allowedEmail ? 7 : null,
        allowed_email: String(args.allowedEmail ?? "").toLowerCase(),
        per_user_limit: Number(args.perUserLimit) || 0,
        user_days_cap: Number(args.userDaysCap) || 365,
        status: "active",
        disabled_at: 0,
        disabled_by: "",
        disabled_note: "",
        created_by: "admin@example.com",
        created_at: 1_700_000_000,
        used: 0,
        unused: count,
        disabled_codes: 0,
      };
      backend.adminCodeBatches = [batch, ...(backend.adminCodeBatches ?? [])];
      backend.adminCodeBatchDetail = {
        ...(backend.adminCodeBatchDetail ?? {}),
        [batchId]: {
          batch,
          codes: codes.map((c) => ({
            id: c.slice(0, 12),
            batch: batch.batch_key,
            batch_id: batchId,
            tier: batch.tier,
            days: batch.days,
            months: batch.months,
            expires_at: batch.expires_at,
            status: "unused",
            note: batch.note,
            created_at: batch.created_at,
            used_at: null,
            used_by: null,
          })),
          redemptions: [],
        },
      };
      return { codes, count, batch_id: batchId, batch_key: batch.batch_key, batch };
    }
    case "admin_list_code_batches":
      return { batches: JSON.parse(JSON.stringify(backend.adminCodeBatches ?? [])) };
    case "admin_code_batch_detail": {
      const id = Number(args.id);
      const d = backend.adminCodeBatchDetail?.[id];
      if (!d) throw "兑换码批次不存在";
      return JSON.parse(JSON.stringify(d));
    }
    case "admin_disable_code_batch": {
      const id = Number(args.id);
      const cur = backend.adminCodeBatches?.find((b) => b.id === id);
      if (cur) {
        cur.status = "disabled";
        cur.unused = 0;
        cur.disabled_codes = (cur.disabled_codes ?? 0) + cur.total_count;
        const d = backend.adminCodeBatchDetail?.[id];
        if (d) d.batch = cur;
      }
      return { ok: true, disabled: cur ? cur.total_count : 0 };
    }
    case "admin_list_shadow_diffs":
      return JSON.parse(JSON.stringify(backend.adminShadowDiffs ?? {
        enabled: false,
        window_days: Number(args.days ?? 14),
        from_day: "2026-12-07",
        summary: { tenants: 0, tighten_tenants: 0, records: 0 },
        diffs: [],
      }));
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
    case "admin_set_membership_suspend": {
      const tid = Number(args.tenantId);
      const suspend = Boolean(args.suspended);
      if (backend.cloudAdmin) {
        backend.cloudAdmin = {
          ...backend.cloudAdmin,
          tenants: backend.cloudAdmin.tenants.map((t) => (t.id === tid ? { ...t, suspended: suspend } : t)),
        };
      }
      return {
        ok: true,
        suspended: suspend,
        changed: 1,
        paused_tasks: suspend ? 2 : 0,
        resumed_tasks: suspend ? 0 : 2,
        tier: suspend ? "free" : "plus",
        ends_at: suspend ? null : 1_800_000_000,
      };
    }
    case "admin_set_usage_timezone": {
      const tz = String(args.timezone ?? "");
      if (tz === "Beijing") throw new Error("时区名无效，请填写 IANA 时区名（如 Asia/Shanghai）");
      if (backend.cloudAdmin) backend.cloudAdmin = { ...backend.cloudAdmin, usage_timezone: tz };
      return { ok: true, timezone: tz };
    }
    case "admin_list_daily_close":
      return { closes: JSON.parse(JSON.stringify(backend.adminDailyClose ?? [])) };
    case "get_referral_summary":
      return JSON.parse(JSON.stringify(backend.referralSummary ?? referralDefault()));
    case "create_referral_code": {
      const cur = backend.referralSummary ?? referralDefault();
      cur.code = cur.code ?? "REFCODE1";
      cur.link = cur.link ?? ("https://cloud.example.test/register?ref=" + cur.code);
      cur.stats.remaining_this_month = Math.max(0, cur.rule.monthly_limit - cur.stats.rewarded_this_month);
      backend.referralSummary = cur;
      return JSON.parse(JSON.stringify(cur));
    }
    case "appeal_referral": {
      const cur = backend.referralSummary ?? referralDefault();
      cur.appeal_note = String(args.note ?? "");
      cur.appealed_at = 1_800_000_000;
      backend.referralSummary = cur;
      return { ok: true };
    }
    case "admin_list_referrals": {
      const cur = backend.adminReferrals ?? {
        rule: { version: "v1", tier: "starter", tier_name: "Starter", days: 7, monthly_limit: 5, same_ip_hint_count: 3 },
        stats: { total: 0, pending: 0, achieved: 0, granted: 0, limit_reached: 0, blocked: 0, revoked: 0, total_reward_days: 0 },
        relations: [], flags: [],
      };
      return JSON.parse(JSON.stringify(cur));
    }
    case "admin_set_referral_rule": {
      const cur = backend.adminReferrals;
      const rule = { version: "v1", tier: "starter", tier_name: "Starter", days: Number(args.rewardDays ?? 7), monthly_limit: Number(args.monthlyLimit ?? 5), same_ip_hint_count: 3 };
      if (cur) cur.rule = rule;
      return { ok: true, rule };
    }
    case "admin_revoke_referral": {
      const cur = backend.adminReferrals;
      const rel = cur?.relations.find((r) => r.id === Number(args.id ?? 0));
      if (rel) {
        rel.reward_status = "revoked";
        rel.risk_status = "revoked";
        rel.risk_reason = String(args.note ?? "");
      }
      return { ok: true, id: Number(args.id ?? 0), revoked_days: 7 };
    }
    case "admin_flag_referral": {
      const cur = backend.adminReferrals;
      const flagged = Boolean(args.flagged);
      const tenantId = Number(args.tenantId ?? 0);
      const rel = cur?.relations.find((r) => r.inviter_id === tenantId);
      if (cur) {
        if (flagged) {
          if (!cur.flags.some((f) => f.tenant_id === tenantId)) {
            cur.flags.push({ tenant_id: tenantId, email: rel?.inviter ?? "old@mail.test", reason: String(args.reason ?? ""), updated_at: 1_800_000_000, appealed_at: 0, appeal_note: "", operator: "admin@example.com" });
          }
        } else {
          cur.flags = cur.flags.filter((f) => f.tenant_id !== tenantId);
        }
      }
      return { ok: true };
    }
    case "admin_reopen_unmatched": {
      const id = Number(args.id ?? 0);
      const row = (backend.adminUnmatched ?? []).find((x) => x.id === id);
      if (!row) throw new Error("待认领流水不存在");
      if (!String(args.note ?? "").trim()) throw new Error("补开订单必须填写原因");
      if (!String(args.email ?? "").trim()) throw new Error("请填写要补开的用户邮箱");
      const orderNo = "TBREOPEN0001";
      if (row) {
        row.status = "linked";
        row.linked_order_no = orderNo;
      }
      backend.adminOrders = [
        ...(backend.adminOrders ?? []),
        {
          order_no: orderNo,
          tenant_id: 2,
          email: String(args.email ?? ""),
          tier: String(args.tier ?? "plus"),
          tier_name: String(args.tier ?? "plus"),
          tier_subtitle: "",
          months: Number(args.months ?? 1),
          pay_cents: row.amount_cents,
          list_price_cents: row.amount_cents,
          price_kind: "regular",
          price_version: "v1",
          status: "paid",
          pay_trade_no: row.trade_no,
          created_at: 1_700_002_000,
          paid_at: 1_700_002_000,
        },
      ];
      return { ok: true, order_no: orderNo, tier: String(args.tier ?? "plus"), months: Number(args.months ?? 1) };
    }
    case "admin_list_incidents": {
      const cur = backend.incidents ?? {
        incidents: [],
        batches: [],
        scopes: [
          { id: "single", label: "单用户异常", hint: "单个用户凭据/设备/任务异常：修复后按实际影响赠送 1～3 天" },
          { id: "regional", label: "区域性 / 部分用户不可用", hint: "区域性/部分用户云端不可用：批量赠送 3～7 天 Starter" },
          { id: "global", label: "大面积不可用 / 核心任务中断", hint: "大面积不可用或核心任务长期中断：批量赠送 7～30 天原套餐等值会员" },
          { id: "severe", label: "严重事件（单独方案）", hint: "数据丢失、重复执行造成明显损失：单独建立补偿方案" },
        ],
      };
      return JSON.parse(JSON.stringify(cur));
    }
    case "admin_create_incident": {
      const cur = backend.incidents ?? { incidents: [], batches: [], scopes: [] };
      const id = (cur.incidents.reduce((m, i) => Math.max(m, i.id), 0) || 0) + 1;
      cur.incidents.push({
        id,
        title: String(args.title ?? ""),
        scope: String(args.scope ?? "regional"),
        started_at: Number(args.startedAt ?? 0),
        ended_at: Number(args.endedAt ?? 0),
        root_cause: String(args.rootCause ?? ""),
        recovery_note: String(args.recoveryNote ?? ""),
        owner: String(args.owner ?? ""),
        public_note: String(args.publicNote ?? ""),
        internal_note: String(args.internalNote ?? ""),
        status: Number(args.endedAt ?? 0) > 0 ? "resolved" : "open",
        policy: "",
        created_by: "admin@example.com",
        created_at: 1_800_000_000,
        updated_at: 1_800_000_000,
        hint: "区域性/部分用户云端不可用：批量赠送 3～7 天 Starter",
        batch_count: 0,
      });
      backend.incidents = cur;
      return { ok: true, id };
    }
    case "admin_update_incident": {
      const cur = backend.incidents;
      const inc = cur?.incidents.find((i) => i.id === Number(args.id ?? 0));
      if (!inc) throw new Error("故障事件不存在");
      if (args.close) {
        inc.status = "closed";
      } else {
        if (args.endedAt != null) inc.ended_at = Number(args.endedAt);
        if (args.recoveryNote != null) inc.recovery_note = String(args.recoveryNote);
        if (args.rootCause != null) inc.root_cause = String(args.rootCause);
        if (args.owner != null) inc.owner = String(args.owner);
        if (args.ended_at != null || inc.ended_at > 0) inc.status = "resolved";
      }
      return { ok: true, id: inc.id, status: inc.status, ended_at: inc.ended_at };
    }
    case "admin_incident_candidates": {
      const cand = backend.incidentCandidates ?? {
        window: { started_at: Number(args.startedAt ?? 0), ended_at: Number(args.endedAt ?? 0), device_pad_secs: 86400 },
        basis: (args.include as string[]) ?? [],
        total: 0,
        groups: [],
        candidates: [],
        summary: "0 人 · 名单摘要 0000000000000000",
      };
      return JSON.parse(JSON.stringify(cand));
    }
    case "admin_create_incident_batch": {
      const cur = backend.incidents ?? { incidents: [], batches: [], scopes: [] };
      const id = (cur.batches.reduce((m, b) => Math.max(m, b.id), 0) || 0) + 1;
      const incidentId = Number(args.incidentId ?? 0);
      const tier = String(args.tier ?? "starter");
      const days = Number(args.days ?? 0);
      const months = Number(args.months ?? 0);
      const ids = (args.tenantIds as number[]) ?? [];
      const batch = {
        id,
        incident_id: incidentId,
        batch_key: `incident:${incidentId}:${String(args.scope ?? "all")}:${id}`,
        tier,
        days,
        months,
        scope: String(args.scope ?? "all"),
        public_note: String(args.publicNote ?? ""),
        reason: String(args.reason ?? ""),
        summary: `${ids.length} 人 · 名单摘要 abcdef0123456789`,
        policy_version: "v1",
        status: "open",
        created_by: "admin@example.com",
        created_at: 1_800_000_000,
        updated_at: 1_800_000_000,
        stats: { total: ids.length, granted: 0, failed: 0, pending: ids.length, notified: 0, unread: 0 },
      };
      cur.batches.push(batch);
      const inc = cur.incidents.find((i) => i.id === incidentId);
      if (inc) inc.batch_count = (inc.batch_count ?? 0) + 1;
      backend.incidents = cur;
      backend.incidentDetail = backend.incidentDetail ?? {};
      backend.incidentDetail[id] = {
        ...batch,
        needs_confirm: ids.length > 50,
        incident: inc ?? null,
        recipients: ids.map((tid, i) => ({
          id: i + 1,
          tenant_id: tid,
          email: `user${tid}@corp.example`,
          affected_tier: "free",
          status: "pending",
          error: "",
          attempts: 0,
          starts_at: 0,
          ends_at: 0,
          notified_at: 0,
          read_at: null,
          unread: false,
        })),
      };
      return { ok: true, batch };
    }
    case "admin_incident_batch": {
      const id = Number(args.id ?? 0);
      const d = backend.incidentDetail?.[id];
      if (!d) throw new Error("补偿批次不存在");
      return JSON.parse(JSON.stringify(d));
    }
    case "admin_run_incident_batch": {
      const id = Number(args.id ?? 0);
      const d = backend.incidentDetail?.[id];
      if (!d) throw new Error("补偿批次不存在");
      if (!args.confirm && d.needs_confirm) {
        throw new Error("该批次为高金额/大范围补偿，需二次确认后才会发放（带 confirm=true 重新提交）");
      }
      let granted = 0;
      let skipped = 0;
      for (const r of d.recipients) {
        if (r.status === "granted") {
          skipped += 1;
          continue;
        }
        r.status = "granted";
        r.ends_at = 1_800_604_800;
        r.notified_at = 1_800_000_000;
        r.unread = true;
        granted += 1;
      }
      d.stats.granted += granted;
      d.stats.pending = 0;
      d.stats.notified += granted;
      d.stats.unread += granted;
      d.status = "done";
      const b = backend.incidents?.batches.find((x) => x.id === id);
      if (b) {
        b.status = "done";
        b.stats = { ...d.stats };
      }
      return { ok: true, status: d.status, granted, failed: 0, skipped };
    }
    case "admin_retry_incident_batch": {
      const id = Number(args.id ?? 0);
      const d = backend.incidentDetail?.[id];
      if (!d) throw new Error("补偿批次不存在");
      if (!d.recipients.some((r) => r.status === "failed")) throw new Error("该批次没有失败项需要重试");
      let granted = 0;
      for (const r of d.recipients) {
        if (r.status === "failed") {
          r.status = "granted";
          r.error = "";
          r.attempts += 1;
          r.ends_at = 1_800_604_800;
          r.notified_at = 1_800_000_000;
          r.unread = true;
          granted += 1;
        }
      }
      d.stats.granted += granted;
      d.stats.failed = 0;
      d.stats.notified += granted;
      d.stats.unread += granted;
      d.status = "done";
      const b = backend.incidents?.batches.find((x) => x.id === id);
      if (b) {
        b.status = "done";
        b.stats = { ...d.stats };
      }
      return { ok: true, status: d.status, granted, failed: 0, skipped: 0 };
    }
    case "admin_export_incident_batch": {
      const id = Number(args.id ?? 0);
      const d = backend.incidentDetail?.[id];
      if (!d) throw new Error("补偿批次不存在");
      const lines = ["batch_key,incident_id,tenant_id,email,affected_tier,status,error,attempts,starts_at,ends_at,notified,read"];
      for (const r of d.recipients) {
        lines.push(`${d.batch_key},${d.incident_id},${r.tenant_id},${r.email},${r.affected_tier},${r.status},"${r.error}",${r.attempts},,${r.ends_at},${r.notified_at > 0 ? "yes" : "no"},${r.read_at ? "yes" : "no"}`);
      }
      return { ok: true, batch_id: id, csv: lines.join("\n") + "\n" };
    }
    case "admin_compensate_user": {
      const tenantId = Number(args.tenantId ?? 0);
      if (!String(args.reason ?? "").trim()) throw new Error("单用户补偿必须填写原因");
      if (!args.incidentId && !String(args.ticket ?? "").trim()) throw new Error("单用户补偿必须关联故障事件或客服工单号");
      const key = `manual:${Number(args.incidentId ?? 0)}:${String(args.ticket ?? "")}:u${tenantId}`;
      const already = (backend.myCompensations ?? []).some((c) => c.batch_key === key);
      if (!already) {
        backend.myCompensations = [
          ...(backend.myCompensations ?? []),
          {
            batch_id: 0,
            batch_key: key,
            incident_title: "",
            tier: String(args.tier ?? "plus"),
            tier_name: String(args.tier ?? "plus") === "plus" ? "Plus" : String(args.tier ?? "plus"),
            days: Number(args.days ?? 0),
            months: Number(args.months ?? 0),
            ends_at: 1_800_604_800,
            notified_at: 1_800_000_000,
            unread: true,
          },
        ];
      }
      return { ok: true, already, batch_key: key, ends_at: 1_800_604_800, days: Number(args.days ?? 0), months: Number(args.months ?? 0) };
    }
    case "list_my_compensations":
      return { items: JSON.parse(JSON.stringify(backend.myCompensations ?? [])), now: 1_800_000_000 };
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
    case "admin_list_refunds":
      return { refunds: JSON.parse(JSON.stringify(backend.adminRefunds ?? [])) };
    case "admin_complete_refund":
      return { ok: true };
    case "admin_list_billing_tasks":
      return { tasks: JSON.parse(JSON.stringify(backend.adminOpsTasks ?? [])) };
    case "admin_done_billing_task":
      return { ok: true };
    case "admin_billing_metrics":
      return JSON.parse(
        JSON.stringify(
          backend.adminBillingMetrics ?? {
            unmatched_pending: 0,
            unmatched_pending_24h: 0,
            partial_open: 0,
            closed_refund_due: 0,
            refunds_pending: 0,
            refunds_pending_amount_cents: 0,
            daily_close_failed: 0,
            tasks_open: 0,
            tasks_overdue: 0,
            paid_orders_24h: 0,
            unmatched_empty_payer_7d: 0,
          },
        ),
      );
    case "claim_membership_order_duplicate": {
      const found = (backend.membershipOrders ?? []).find((o) => o.order_no === args.orderNo);
      if (!found) throw "订单不存在";
      if (String(args.tradeNo ?? "").trim().length < 8) throw "交易号至少填写后 8 位";
      return JSON.parse(JSON.stringify(found));
    }
    case "admin_list_billing_appeals":
      return { appeals: JSON.parse(JSON.stringify(backend.adminAppeals ?? [])) };
    case "admin_approve_billing_appeal": {
      const list = (backend.adminAppeals ?? []).map((a) =>
        a.id === args.id
          ? { ...a, status: "resolved", admin_note: String(args.note ?? ""), refund_no: a.kind === "refund_request" ? "RFTEST0001" : "" }
          : a,
      );
      backend.adminAppeals = list;
      return { ok: true, appeal: list.find((a) => a.id === args.id) ?? null };
    }
    case "admin_reject_billing_appeal": {
      const list = (backend.adminAppeals ?? []).map((a) =>
        a.id === args.id ? { ...a, status: "rejected", admin_note: String(args.note ?? "") } : a,
      );
      backend.adminAppeals = list;
      return { ok: true, appeal: list.find((a) => a.id === args.id) ?? null };
    }
    case "list_billing_appeals":
      return JSON.parse(JSON.stringify(backend.appeals ?? []));
    case "submit_billing_appeal": {
      const list = backend.appeals ?? [];
      const appeal: BillingAppeal = {
        id: list.length + 1,
        kind: String(args.kind),
        order_no: String(args.orderNo ?? ""),
        trade_no: String(args.tradeNo ?? ""),
        paid_at: String(args.paidAt ?? ""),
        reason: String(args.reason ?? ""),
        eligible: args.kind === "refund_request",
        status: "pending",
        admin_note: "",
        refund_no: "",
        created_at: 1_800_000_000,
        updated_at: 1_800_000_000,
        resolved_at: 0,
      };
      backend.appeals = [appeal, ...list];
      return JSON.parse(JSON.stringify(appeal));
    }
    case "check_refund_eligibility":
      return { eligible: true, reason: "7 天内未使用，符合全额退款条件" };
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
        ...(backend.cloudMeta ?? {}),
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
      const plan = args.plan as { schedule: TaskConfig["schedule"]; account_ids: string[]; start_paused?: boolean; zepp?: Partial<ReturnType<typeof defaultStepSettings>> };
      const base = backend.config.tasks.length;
      const ids = plan.account_ids.map((account_id, index) => {
        const id = "zepp-step-" + (base + index + 1);
        backend.config.tasks.push({ id, kind: "zepp-step", name: String(args.name), enabled: !plan.start_paused, cloud: false, schedule: plan.schedule, account_id, ...defaultStepSettings(), ...(plan.zepp ?? {}) });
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
    case "check_cloud_quota":
      return backend.cloudQuota ? JSON.parse(JSON.stringify(backend.cloudQuota)) : null;
    case "set_task_cloud":
      if (backend.cloudToggleError) throw backend.cloudToggleError;
      backend.config = {
        ...backend.config,
        tasks: backend.config.tasks.map((t) =>
          t.id === args.id ? { ...t, cloud: Boolean(args.enabled), ...(args.activate === true && { enabled:true }) } : t,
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
    case "agent_send":
      if (backend.aiSendError) throw backend.aiSendError;
      if (backend.aiSend) return backend.aiSend;
      return backend.aiTurn ?? {
        mode: "local",
        outcome: "answered",
        reply: "当前有 1 项任务。",
        results: [{
          tool: "task.list",
          title: "今天的任务",
          fetchedAt: "09:00",
          rows: [{ id: zepp.id, title: zepp.name, value: "08:30", subtitle: "每天" }],
        }],
      };
    case "agent_stop":
      return null;
    case "agent_preview":
      return backend.aiPreview ?? {
        id: String(args.planId),
        tool: "task.create",
        risk: "write",
        goal: "创建一个刷步任务",
        target: "",
        location: "本机",
        changes: [],
        missing: [],
        issues: [],
        impact: "会新增一项任务，并在设定的时间执行",
        args: args.args,
      };
    case "agent_confirm":
      if (backend.aiConfirmError) throw backend.aiConfirmError;
      if (backend.aiConfirm) return backend.aiConfirm;
      return backend.aiConfirmTurn ?? {
        mode: "local",
        outcome: "success",
        reply: "已创建并启用任务。",
        progress: [
          { key: "read", title: "读取任务配置与账号", state: "done" },
          { key: "validate", title: "通过字段和调度校验", state: "done" },
          { key: "save", title: "保存任务", state: "done" },
          { key: "verify", title: "重新读取并核对结果", state: "done" },
        ],
        results: [{
          tool: "task.create",
          title: "任务已创建",
          fetchedAt: "09:00",
          rows: [{ id: zepp.id, title: "新任务", value: "已启用", subtitle: "每天 09:00" }],
        }],
      };
    case "agent_cancel":
      return null;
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
