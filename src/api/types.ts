import type { StepMode, StepSegment, StepSettings } from "../zeppPlan";
export type { StepMode, StepSegment, StepSettings };

export interface Account {
  /** 稳定标识：任务绑定与云端凭据主体都用它，改账号/密码/启停都不变 */
  id: string;
  user: string;
  password: string;
  enabled: boolean;
}

/** 单个任务的时间表。从全局下放到任务级：刷步和签到各有各的时间。 */
export interface Schedule {
  times: string[];
  /** 0=周日 … 6=周六 */
  weekdays: number[];
  /** 往后抖动的最大分钟数，0=准点 */
  jitter_mins: number;
}

/**
 * 任务类型的参数。`kind` 是判别字段（后端 `#[serde(tag = "kind")]`）。
 * 加新任务类型时在这里加一个成员，并在 TaskCard 里加一个参数编辑区。
 */
export type DailySite = "workbuddy" | "workbuddy-ai" | "xingchi" | "minimax" | "modelscope" | "agentrouter" | "agentrouter-claim";
export interface DailyBinding { site: DailySite; accountId?: string; password?: string; target?: string; alias: string; token: string }
/**
 * 账号密码绑定的凭据策略。
 * - `token`：登录一次换长期令牌，密码不留下（推荐）。
 * - `password`：把账号密码存进系统凭据，每次执行前重新登录。
 */
export type LoginStrategy = "token" | "password";
/** 支持账号密码直连的站点：登录接口没开人机验证的那几家。 */
export const PASSWORD_SITES: DailySite[] = ["agentrouter", "agentrouter-claim"];
/**
 * 刷步任务的步数设置：旧字段 min_step/max_step/verify/auto_bind 与新字段平铺在同一层。
 * `auto_bind` 允许缺省（旧配置 / 旧测试夹具不带它），读的时候按 `?? true` 处理，
 * 因此这里从 `StepSettings` 的必填字段里摘掉再做成可选。
 */
export interface ZeppStepSpec extends Omit<StepSettings, "auto_bind"> {
  kind: "zepp-step";
  account_id: string;
  auto_bind?: boolean;
}
export type TaskSpec =
  | ZeppStepSpec
  | { kind: "site-checkin"; template: string; connection: string }
  | { kind: "daily-checkin"; site: DailySite }
  | { kind: "manual-checkin"; site: string; confirmed_day?: string | null };

export type TaskKind = TaskSpec["kind"];

interface TaskBase {
  id: string;
  name: string;
  enabled: boolean;
  /**
   * 由云端执行：这台电脑不再跑它，只把计划同步给云端，由云端按计划代为执行。
   * 只经 `setTaskCloud` 变更（后端先上传凭据、成功才置位），不随 `saveConfig` 改。
   */
  cloud: boolean;
  schedule: Schedule;
}

/** 刷步任务：TaskSpec 用 serde flatten 平铺进 TaskConfig，这里用交叉类型还原 */
export type ZeppStepTask = TaskBase & Extract<TaskSpec, { kind: "zepp-step" }>;
/** 站点签到任务：引用一个站点模板与一条站点授权 */
export type SiteCheckinTask = TaskBase & Extract<TaskSpec, { kind: "site-checkin" }>;
export type DailyCheckinTask = TaskBase & Extract<TaskSpec, { kind: "daily-checkin" }> & { binding_id?: string };
/** 人工提醒签到。confirmed_day 是用户自我确认日期，不是站点回执。 */
export type ManualCheckinTask = TaskBase & Extract<TaskSpec, { kind: "manual-checkin" }>;

export type TaskConfig = ZeppStepTask | SiteCheckinTask | ManualCheckinTask | DailyCheckinTask;

/**
 * 任务上可以直接改的字段。
 * 签到任务的模板与授权引用不在其中：它们只经绑定、解绑命令变更。
 */
type ZeppEditable =
  | keyof StepSettings
  | "account_id";
export type TaskPatch = Partial<Pick<TaskBase, "name" | "enabled">> &
  Partial<Pick<ZeppStepSpec, "account_id"> & Pick<StepSettings, Exclude<ZeppEditable, "account_id">>>;

/** 新建刷步任务：界面多选账号，保存时按账号拆成 N 条单账号任务 */
export interface ZeppTaskPlan {
  start_paused?: boolean;
  schedule: Schedule;
  account_ids: string[];
  /** 批量创建时一次性带给每个账号任务的步数设置；不传走默认 */
  zepp?: StepSettings;
}

/** 把平铺的 TaskConfig 收成带 kind 判别的 spec，便于按类型分支 */
export function specOf(t: TaskConfig): TaskSpec {
  if (t.kind === "site-checkin") {
    return { kind: t.kind, template: t.template, connection: t.connection };
  }
  if (t.kind === "daily-checkin") return { kind: t.kind, site: t.site };
  if (t.kind === "manual-checkin") {
    return { kind: t.kind, site: t.site, confirmed_day: t.confirmed_day };
  }
  return {
    ...(t as ZeppStepSpec),
    auto_bind: t.auto_bind ?? true,
  };
}

export interface AppConfig {
  daily_bindings?: Record<string, string>;
  schema: number;
  handoffs?: Record<string, { pending: boolean; cloud: boolean }>;
  accounts: Account[];
  tasks: TaskConfig[];
  sleep_gap_secs: number;
  /** 开机自启（由软件维护注册表） */
  autostart: boolean;
  task_notifications?: boolean;
  /** 站点授权。只经绑定/解绑命令增删；保存配置时后端以自己手里的为准 */
  site_connections: SiteConnection[];
  /** 用户添加的站点（探测生成、确认后保存）。由添加/移除站点命令维护 */
  site_templates?: SiteTemplate[];
  /** AI 管家的模型设置（不含密钥）。由 AI 设置命令维护，保存配置时后端以自己手里的为准 */
  ai?: import("./agent").AgentAiSettings;
}

export interface AccountResult {
  user: string;
  success: boolean;
  step: number | null;
  cloud_step: number | null;
  reading?: {
    business_day: string;
    before?: number | null;
    before_at?: string | null;
    after_at?: string | null;
    before_error?: boolean;
  } | null;
  device: string;
  message: string;
  elapsed_ms: number;
  from_cache: boolean;
  /** 按规则跳过（已达上限 / 目标已达成 / 最小间隔未到等）：不算失败 */
  skipped?: boolean;
}

/** 「指定设备」下拉里的一个选项（后端 `zepp_list_devices` 返回） */
export interface ZeppDeviceView {
  device_id: string;
  display_name: string;
  is_default: boolean;
  selected: boolean;
}

export interface RunRecord {
  connection_id?: string | null;
  binding_id?: string | null;
  id: string;
  time: string;
  trigger: string;
  /** 旧日志没有这两个字段，读进来是空串 */
  task_id: string;
  task_name: string;
  results: AccountResult[];
  success: number;
  failed: number;
  system_event?: { level: "error" | "info"; category: string; detail: string } | null;
  /** 站点签到记录的结论；刷步记录与加签到之前的旧日志没有这个字段 */
  checkin?: CheckinResult | null;
}

export interface LastRun {
  time: string;
  trigger: string;
  task_id: string;
  task_name: string;
  results: AccountResult[];
  success: number;
  failed: number;
  checkin?: CheckinResult | null;
}

/** 每个任务各自的下次执行时间 */
export interface TaskStatus {
  task_id: string;
  next_run: string;
  /** 本机调度器给出的 Unix 秒，含抖动和重试。无计划时为 null。 */
  next_run_at?: number | null;
  has_retry: boolean;
}

/** 此刻正在执行的任务。`kind` 是任务类型 id；启动时的签到核实用 `recover`。 */
export interface RunningTask {
  task_id: string;
  task_name: string;
  kind: string;
}

/** 还需要人去站点核对的某一天签到。不含凭据：账号只有脱敏标签。 */
export interface UnverifiedDay {
  /** 确认核对过时原样传回 */
  key: string;
  /** 对应任务 id；界面据此把提醒挂回任务卡 */
  task_id?: string;
  site: string;
  /** 脱敏账号；授权已解绑时为空串 */
  account: string;
  business_day: string;
  trigger: string;
  detail: string;
}

/** 一条待核实 / 待确认的签到登记（含用户已经确认过的），任务卡据此收起待处理 */
export interface PendingCheckin {
  key: string;
  task_id: string;
  site: string;
  account: string;
  business_day: string;
  trigger: string;
  detail: string;
  acknowledged: boolean;
}

export interface Status {
  next_run: string;
  /** 本机各任务中最早的 next_run_at（Unix 秒）。 */
  next_run_at?: number | null;
  last: LastRun | null;
  tasks: TaskStatus[];
  /** 正在进行的账号绑定；没有时为 null */
  binding: BindProgress | null;
  /** 此刻正在执行的任务；没有时为 null。界面上的「正在执行」以它为准 */
  running: RunningTask | null;
  /** 结果待核实或签到待确认、还没有人确认核对过的签到 */
  unverified: UnverifiedDay[];
  /** 所有待核实 / 待确认的签到（含已确认过的）；旧服务端没有这个字段 */
  pending_checkins?: PendingCheckin[];
  /** 这次启动读配置时出的状况（读不出来、损坏留档、找回留档） */
  config_notes: string[];
  /** 配置文件读不出来：这次运行的修改不会保存 */
  config_readonly: boolean;
}

// ---------- 站点签到 ----------

/** 核验结论。`code` 是判别字段（后端 `CheckinOutcome`），kebab-case。 */
export type CheckinOutcome =
  | { code: "user-action-required" | "user-confirmed" | "deferred"; detail: string }
  | { code: "checked-in"; receipt: string }
  | { code: "already-checked-in"; evidence: string }
  | { code: "unconfirmed"; detail: string }
  | { code: "skipped"; reason: string }
  | { code: "needs-verification"; detail: string }
  | { code: "needs-auth"; reason: string }
  | { code: "site-rejected"; detail: string }
  | { code: "refused"; detail: string }
  | { code: "retryable"; detail: string };

/** 站点额度：余额，以及「多少额度单位等于 1 美元」的换算比例。 */
export interface Balance {
  quota: number;
  per_unit: number;
}

/** WorkBuddy 积分余额快照。旧记录没有这个字段。 */
export interface CreditsReading {
  /** 剩余积分 */
  remaining: number;
  /** 读取时间（北京时间） */
  at: string;
}

/** 一次运行读到的站点额度：签到前、签到后。读不到的那一头就没有。 */
export interface BalanceReading {
  before?: Balance | null;
  after?: Balance | null;
  before_at?: string | null;
  after_at?: string | null;
  remaining_quota?: number | null;
  available_magicubes?: number | null;
  used_quota?: number | null;
  today_usd?: number | null;
  month_usd?: number | null;
  ledger_usd?: number | null;
  reward?: { amount: number; unit: "积分" | "额度" | "魔粒" } | null;
  delayed?: boolean;
  credits?: CreditsReading | null;
}

/** 一次签到执行的完整结果。不含凭据。 */
export interface CheckinResult {
  site: string;
  template_id: string;
  template_version: number;
  adapter_version: string;
  login_method: string;
  /** 脱敏账号 */
  account: string;
  /** WorkBuddy 回执的账号归属摘要。 */
  receipt_account_key?: string;
  /** 业务日（任务计划日） */
  business_day: string;
  outcome: CheckinOutcome;
  elapsed_ms: number;
  /** 签到前后读到的余额；模板没声明怎么读、或这次没读到，就没有这个字段 */
  balance?: BalanceReading;
  /** 站点限流时要求的最短重试间隔（秒） */
  retry_after?: number;
}

export interface WorkbuddyLoginState {
  days_left: number | null;
  receipt_account_key: string | null;
}

/** 站点签到模板。只列界面用得到的字段。 */
export interface SiteTemplate {
  id: string;
  version: number;
  label: string;
  origin: string;
  /** 与主域名等价的备用入口（站点公告里的「备用域名」）。没有就不出现这个字段 */
  alt_origins?: string[];
  /**
   * `Relogin` 退出后重新登录即签到；`Click` 页面上有独立的签到按钮。
   * `Click` 只列 `status.api`：能不能由云端执行要看它有没有状态查询接口。
   */
  action:
    | { Relogin: object }
    // `status` 写成可选：自行添加的站点，模板是外部输入，界面上不替它担保字段齐全
    | { Click: { status?: { api?: string | null } | null } };
  methods: { id: string; label: string; verified: boolean }[];
  /**
   * 模板健康度。只有本机连续跑通过程的站点才是 `verified`；
   * 探测生成的草稿与尚未实测的内置站点都是 `pending`。
   */
  status?: "verified" | "pending" | "stale" | "broken";
  /** 最近一次本机验证通过的日期（`YYYY-MM-DD`），没有实测记录时为空 */
  verified_at?: string | null;
}

/**
 * 站点授权的引用记录。不含凭据：会话在应用管理的浏览器配置目录里。
 * 这里只列界面读的字段，其余（账号标识、浏览器标识）由后端保管。
 */
export interface SiteConnection {
  id: string;
  template: string;
  /** 绑定时选定的站点入口；没有这个字段表示主域名 */
  origin?: string;
  login_method: string;
  /** 脱敏的账号标签 */
  account_label: string;
  /** `ok` / `needs-auth` */
  auth_state: string;
  /** 因为这个授权被系统暂停的任务 */
  paused_tasks: string[];
  verification?: { first_day: string; verified_day: string | null };
}

export interface BindProgress {
  template: string;
  site: string;
  /** 给已有授权重新登录，还是绑定新账号 */
  reauth: boolean;
}

/** `site-bind-complete` 事件的负载。 */
export interface BindComplete {
  ok: boolean;
  template: string;
  site: string;
  /** 成功时才有 */
  connection?: string;
  account?: string;
  login_method?: string;
  /** 授权回调是否被直接捕获。false 表示只确认了站点已登录，没有签到回执 */
  captured?: boolean;
  /** 这次登录本身的签到结论 */
  receipt?: CheckinOutcome;
  /** 给已有授权重新登录，而不是绑定新账号 */
  reauth?: boolean;
  /** 涉及的任务：从任务卡片进来的，或者这次绑定新建的 */
  task?: string | null;
  /** 这次绑定顺带新建了一个签到任务（任务由后端建，不靠这条事件） */
  created?: boolean;
  /** 失败时才有 */
  error?: string;
  /** 这次绑定使用的站点入口（主域名或备用域名） */
  origin?: string;
}

/** 只读探测认出的签到方式 */
export type CheckinKind = "independent" | "on-login" | "none";

export interface LoginOffer {
  id: string;
  label: string;
  /** 这个站点开没开 */
  enabled: boolean;
}

/**
 * 只读探测的结果，连同按它生成的站点模板草稿。
 * 探测只发不带凭据的 GET，认出的是「站点自报的家门」，不是验收。
 */
export interface ProbeReport {
  origin: string;
  /** 程序类型，如 `new-api` */
  kind: string;
  label: string;
  version: string | null;
  login_methods: LoginOffer[];
  checkin: CheckinKind;
  /** 多少额度单位等于 1 美元 */
  quota_per_unit: number | null;
  /** 添加之前应该知道的事 */
  notes: string[];
  /** 用户确认后原样交给 `addCheckinSite`，后端会再校验一遍 */
  template: SiteTemplate;
}

/** 云端 `/api/meta` 的自报信息：用来确认地址是 TimerBox 云端、接口版本兼容。 */
export interface CloudTrial {
  state: "eligible" | "full" | "active" | "expired" | "transition" | "unavailable" | "paid";
  days: number; ends_at: number | null; tasks: number; accounts: number; runs: number; ai: number;
}
export interface TrialPolicy {
  open: boolean; days: number; tasks: number; accounts: number; runs: number; ai: number; daily_slots: number;
}
export interface TrialReport {
  enabled: boolean; policy: TrialPolicy; affected_users: number; affected_tasks: number;
  total: number; active: number; today: number; paid: number; transition: number; runs: number;
}
export interface CloudMeta {
  trial?: CloudTrial | null;
  service: string;
  version: string;
  api_version: number;
  /** 老服务未声明快照协议时，桌面端返回 0。 */
  snapshot_schema?: number;
  registration: "invite" | "open" | "closed";
  /** 云端当前是否开放自助注册。旧服务端没有这个字段，按未开放处理。 */
  register_open?: boolean;
  /** 云端是否支持会员中心（旧服务端没有这个字段，按不支持处理）。 */
  membership?: boolean;
  /** 会员开关当前状态（决定免费额度口径与注册赠送说明）；旧服务端没有这个字段，按关闭处理。 */
  membership_enabled?: boolean;
  revision?: string | null;
  built_at?: string | null;
}

/**
 * 云端手里的一份凭据是「谁」的。
 * 只用于展示：`label` 与 `current` 都是掩码，凭据本身不在前端出现。
 */
export interface CloudCred {
  task_id: string;
  /** 云端存着的那份凭据对应的账号（已掩码）；没传过是空的 */
  label: string;
  /** 本地现在该用的账号；与 label 不同，说明本地换过账号而云端那份还是旧的 */
  current: string;
}

/**
 * 桌面端的云端连接状态。
 * `origin` 为空表示用编译进二进制的默认地址（`default_origin`）。
 * 设备令牌不在这个结构里：它只存在后端的加密文件里。
 */
export interface CloudState {
  origin: string;
  default_origin: string;
  /**
   * 当前生效的云端地址是明文 http（非回环）：登录密码、设备令牌和站点登录会话
   * 会在网络上明文传输。为 true 时界面必须常驻警告，不能只留控制台日志。
   */
  insecure: boolean;
  /**
   * 官方地址还没配（编译时没设 `TIMERBOX_CLOUD_ORIGIN`，还是示例域名）。
   *
   * 为 true 时不能把用户往「测试连接」上引：那个域名不存在，报的错看起来
   * 像产品坏了。界面应改成提示填自己的服务器。
   */
  default_is_placeholder: boolean;
  paired: boolean;
  logged_in: boolean;
  account_email: string;
  account_is_admin: boolean;
  email: string;
  device_name: string;
  device_id: number;
  /** Unix 秒；0 = 从未同步 */
  last_sync: number;
  last_error: string;
  /** 云端不再认这台电脑（设备在网页上被吊销）之后留下的说明；重新配对时清掉 */
  revoked_notice: string;
  /**
   * 凭据没传上去的原因。与 `last_error` 分开：一次成功的同步不会清掉它，
   * 只有这份凭据重新上传成功才会 —— 否则「密码改了没传上去」会被顺手抹掉。
   */
  cred_error: string;
  /** 「由云端执行」的任务在云端那边各自拿着谁的账号 */
  creds: CloudCred[];
  /** 本次注册操作附带的注册赠礼（方案 §3.8）；重新读取云端状态时不存在 */
  register_gift?: RegisterGift | null;
}

export interface AppCloudDashboard {
  cloud_run_quota?: { used: number; limit: number; timezone: string; reset_at?: number } | null;
  email: string;
  is_admin: boolean;
  /** 会员状态、额度与用量（方案 §8 可选字段；旧服务端没有，按未提供处理）。 */
  membership?: MembershipStatus | null;
  /** 未读站内通知条数（旧服务端没有，按 0 处理）。 */
  unread_notices?: number;
  /** 云端是否提供桌面管理接口；旧服务没有这个字段，不要当成 true。 */
  admin_api?: boolean;
  tasks: {
    local_id: string;
    kind: string;
    name: string;
    executor: "local" | "cloud";
    enabled: boolean;
    schedule: Partial<Schedule> | null;
    /** 云端调度的 Unix 秒。0 待规划，null 无执行点，旧服务可能不返回。 */
    next_run_at?: number | null;
    /** 任务计划使用的 IANA 时区。 */
    timezone?: string;
    cloud_capable?: boolean;
    device_id: number | null;
    device_name: string | null;
    updated_at: number;
  }[];
  devices: {
    id: number;
    name: string;
    last_seen_at: number | null;
    created_at: number;
  }[];
  runs: {
    id: string;
    /** 和 task_local_id 联合匹配任务。旧记录缺设备时不推断归属。 */
    device_id?: number | null;
    site?: string | null;
    account?: string | null;
    task_local_id: string;
    business_day?: string;
    elapsed_ms?: number;
    retry_after?: number | null;
    balance_json?: string | null;
    outcome: string;
    /** 服务端附带的结论中文名；旧服务端不返回，客户端用本地映射兜底。 */
    outcome_label?: string;
    detail: string;
    trigger: string;
    /** 服务端附带的触发方式中文名；旧服务端不返回。 */
    trigger_label?: string;
    /** 云端确认忽略的时间（Unix 秒）；新服务端返回，旧服务端没有该字段。 */
    acked_at?: number | null;
    created_at: number;
  }[];
  jobs: {
    id: string;
    device_id?: number | null;
    task_local_id: string;
    kind: string;
    business_day: string;
    status: string;
    /** 服务端附带的作业状态中文名；旧服务端不返回。 */
    status_label?: string;
    attempts?: number;
    /** Unix 秒。仅 queued 且 attempts > 0 时表示下次重试。 */
    run_at?: number;
    trigger: string;
    /** 服务端附带的触发方式中文名；旧服务端不返回。 */
    trigger_label?: string;
    /** 服务端附带的类型中文名；旧服务端不返回。 */
    kind_label?: string;
    detail: string;
    /** 云端确认忽略的时间（Unix 秒）；新服务端返回，旧服务端没有该字段。 */
    acked_at?: number | null;
    updated_at: number;
  }[];
}

/** 确认忽略一条云端异常（执行记录或云端作业）。 */
export interface AppCloudIssueAck {
  kind: "run" | "job";
  id: string;
}

/** 云端管理员概览。字段名与云端 JSON 一致（snake_case）。 */
export interface CloudAdminTenant {
  id: number;
  email: string;
  is_admin: boolean;
  status: "active" | "disabled" | string;
  /** 服务端附带的中文状态；旧服务端不返回。 */
  status_label?: string;
  /** 注册来源：open / invite / admin；旧服务端不返回。 */
  source?: "open" | "invite" | "admin" | string;
  /** 服务端附带的中文来源；旧服务端不返回。 */
  source_label?: string;
  created_at: number;
  /** `tenants.plan` 原始值；旧服务端不返回。 */
  plan?: string;
  /** 有效档位（`plan` 与有效订阅中较高者）；旧服务端不返回。 */
  tier?: string;
  /** 有效订阅到期时间（Unix 秒）；没有有效订阅为 null。 */
  current_period_end?: number | null;
  /** 会员权益是否被管理员暂停；旧服务端不返回。 */
  suspended?: boolean;
}

export interface CloudAdminSite {
  site: string;
  daily_cap: number;
  status: "open" | "paused" | string;
  /** 服务端附带的中文状态；旧服务端不返回。 */
  status_label?: string;
  used_today: number;
}

export interface CloudAdminAudit {
  tenant_id: number | null;
  at: number;
  actor: string;
  action: string;
  /** 服务端附带的中文动作名与详情；旧服务端不返回。 */
  action_label?: string;
  detail: string;
  detail_label?: string;
}

export interface CloudAdminOverview {
  registration: "invite" | "open" | "closed" | string;
  /** 服务端附带的注册方式中文名；旧服务端不返回。 */
  registration_label?: string;
  smtp_configured: boolean;
  key_version: number;
  tenants: CloudAdminTenant[];
  sites: CloudAdminSite[];
  audit: CloudAdminAudit[];
  /** 新版服务返回的运营聚合指标；旧版服务没有这些可选字段。 */
  stats?: CloudAdminStats;
  trends?: CloudAdminDay[];
  workers?: CloudAdminWorker[];
  zepp_egresses?: { id: string; kind: string; summary: string; bound_accounts: number; cooldown_seconds: number }[];
  /** 会员开关（`settings.membership_enabled`）；旧服务端不返回。 */
  membership_enabled?: boolean;
  /** 每日执行额度的统一计量时区（`settings.usage_timezone`，默认 Asia/Shanghai） */
  usage_timezone?: string;
  /** 商业概览；旧服务端不返回。 */
  business?: CloudAdminBusiness;
  /** 首发赠送批次进度；旧服务端不返回。 */
  launch_gift?: CloudAdminLaunchGift;
}

export interface CloudAdminPlanCount {
  tier: string;
  count: number;
}

export interface CloudAdminConversion {
  free_base: number;
  paid_users: number;
  rate_pct: number | null;
}

export interface CloudAdminRenewalDay {
  day: string;
  expired: number;
  renewed: number;
  churned: number;
}

export interface CloudAdminRenewal {
  expired_users: number;
  renewed_users: number;
  churned_users: number;
  rate_pct: number | null;
  trend: CloudAdminRenewalDay[];
}

export interface CloudAdminCapacity {
  runs_today: number;
  runs_7d: number;
  queued_jobs: number;
  due_jobs: number;
  oldest_due_seconds: number;
  job_latency_avg_secs: number | null;
  job_latency_max_secs: number | null;
  finished_jobs_7d: number;
  retry_jobs_7d: number;
  retry_rate_pct: number | null;
  plan_utilization_pct: number | null;
  paid_tenants_with_limit: number;
  site_saturation_pct: number | null;
  busiest_site: string | null;
  storage_cost: string;
  compute_cost: string;
  uncollected: string[];
}

export interface CloudAdminBusiness {
  active_paid: number;
  legacy: number;
  new_paid_30d: number;
  paid_30d_cents: number;
  refunds_30d_cents: number;
  refunds_30d: number;
  expiring_7d: number;
  unmatched_pending: number;
  paid_subs: number;
  plan_counts: CloudAdminPlanCount[];
  window_days: number;
  /** 旧服务端不返回转化/续费/容量字段 */
  conversion?: CloudAdminConversion;
  renewal?: CloudAdminRenewal;
  capacity?: CloudAdminCapacity;
}

export interface CloudAdminLaunchGift {
  batch_key: string;
  cutoff: number | null;
  granted: number;
  failed: number;
  last_at: number | null;
}

/** 会员档位额度与用量（`/api/app/membership` 与 dashboard.membership 同形）。 */
export interface MembershipEntitlements {
  cloud_tasks: number;
  cloud_accounts: number;
  devices: number;
  daily_cloud_runs: number;
  log_retention_days: number;
  webhook: boolean;
  batch_create: boolean;
  /** 官方云端 AI 每日请求次数（按会员档位）；旧服务端没有该字段，或会员开关关闭时 Free 为 0 */
  ai_daily_limit?: number;
  /** 已废弃：人工支持不再承诺，接口保留返回 0 供旧客户端兼容 */
  support_hours?: number;
}

export interface MembershipDailyRuns {
  used: number;
  limit: number;
  timezone: string;
  reset_at: number;
}

export interface MembershipUsage {
  cloud_tasks: number;
  cloud_accounts: number;
  devices: number;
  daily_cloud_runs: MembershipDailyRuns;
}

export interface MembershipStatus {
  trial?: CloudTrial | null;
  tier: string;
  name: string;
  subtitle: string;
  status: string;
  current_period_end: number | null;
  /** 当前与待生效权益区间（旧服务端不返回）；pending=true 表示还未开始生效 */
  periods?: MembershipPeriod[];
  /** 会员权益是否被管理员暂停（旧服务端不返回） */
  suspended?: boolean;
  /** 被暂停的原档位（如 plus） */
  suspended_tier?: string | null;
  /** 暂停中的订阅剩余到期时间（恢复后继续生效） */
  suspended_until?: number | null;
  /** 管理员填写的暂停原因 */
  suspended_note?: string | null;
  subscription_tier?: string | null;
  subscription_source?: string | null;
  subscription_source_ref?: string | null;
  first_purchase_used?: boolean;
  auto_renew?: boolean;
  membership_enabled: boolean;
  /** 支付宝个人收款码图片（data URL）；云端没配时为 null。 */
  alipay_qr?: string | null;
  entitlements: MembershipEntitlements;
  usage: MembershipUsage;
  /** 累计成果（方案 §9.3）；旧服务端没有该字段时为 null。 */
  achievements?: MembershipAchievements | null;
  /** 注册赠礼（方案 §3.8）：注册时获得的 Starter 及其到期时间；没有时为 null。 */
  register_gift?: RegisterGift | null;
}

/** 会员中心「累计成果」：只统计真实云端运行记录，不换算虚构时长。 */
export interface MembershipAchievements {
  /** 今日计量窗口内的云端成功完成数 */
  today_done: number;
  /** 累计成功完成数 */
  total_success: number;
  /** 托管任务数（由云端执行的任务） */
  hosted_tasks: number;
  /** 连续正常运行天数（今天还没跑时从昨天起数） */
  streak_days: number;
  /** 计量时区（决定「今日」与自然日切分） */
  timezone: string;
}

/** 新用户注册赠送（方案 §3.8）：1 个月 Starter。 */
export interface RegisterGift {
  granted: boolean;
  tier: string;
  tier_name: string;
  tier_subtitle: string;
  months: number;
  end_at: number;
  /** 赠礼对应的订阅此刻正在生效 */
  active: boolean;
  suspended?: boolean;
}

/** 会员有效期变化明细的一条记录（购买、兑换、赠送、补偿、调整等）。 */
export interface MembershipEvent {
  id: number;
  kind: string;
  label: string;
  tier: string;
  tier_name: string;
  days: number;
  old_end_at: number | null;
  new_end_at: number | null;
  created_at: number;
}

export interface MembershipHistoryPage {
  items: MembershipEvent[];
}

export interface MembershipPlanPeriod {
  months: number;
  price_cents: number;
  first_price_cents: number | null;
}

export interface MembershipPlan {
  tier: string;
  name: string;
  subtitle: string;
  monthly_price_cents: number;
  max_tasks: number;
  max_accounts: number;
  max_devices: number;
  daily_runs: number;
  log_retention_days: number;
  webhook: boolean;
  batch_create: boolean;
  /** 官方云端 AI 每日请求次数（按会员档位）；旧服务端没有该字段 */
  ai_daily_limit?: number;
  /** 已废弃：人工支持不再承诺，保留字段给旧客户端兼容 */
  support_hours?: number;
  sort_order: number;
  periods: MembershipPlanPeriod[];
}

export interface BillingOrder {
  order_no: string;
  tier: string;
  tier_name: string;
  tier_subtitle: string;
  months: number;
  channel: string;
  list_price_cents: number;
  pay_cents: number;
  price_kind: "first" | "regular" | string;
  /** 下单时的价格表版本（旧服务端没有该字段） */
  price_version?: string;
  status: "pending" | "partial" | "paid" | "expired" | "cancelled" | "refunded" | "closed_refund_due" | string;
  created_at: number;
  expires_at: number;
  paid_at: number | null;
  remaining_seconds: number;
  /** 以下为误付认领/补差字段（P1，旧服务端不返回） */
  paid_cents?: number;
  remaining_cents?: number;
  topup_cents?: number;
  topup_issued_at?: number | null;
  topup_expires_at?: number | null;
  topup_remaining_seconds?: number;
  overpay_cents?: number;
  claim_count?: number;
  /** P3：误付认领截止时间（过期/取消单为过期后 7 天；已支付单为到账后 7 天） */
  claim_window_ends_at?: number;
  /** P3-4：部分付款补差截止时间（仅 partial 返回） */
  partial_deadline?: number | null;
  /** P3-4：距补差截止的剩余秒数 */
  partial_remaining_seconds?: number;
}

/** 可认领的误付/重复付款流水（扫描结果，P3 起不再返回完整交易号）。 */
export interface ClaimCandidate {
  candidate_id: number;
  amount_cents: number;
  trans_dt: string;
  paid_at: number;
  other_account_masked: string;
}

export interface ClaimScanResult {
  order_no: string;
  candidates: ClaimCandidate[];
}

/** 重复付款处理动作：转同档续费或申请退款。 */
export type DuplicateAction = "renew" | "refund";

/** 套餐配额超限（服务端结构化错误，`cloud_task_limit_reached` 等）。 */
export interface CloudQuotaError {
  code: string;
  error: string;
  used: number;
  limit: number;
  required_tier: string;
}

/** 到期降级后受影响的一条云端任务（`/api/app/membership/downgrade`）。 */
export interface DowngradeTask {
  local_id: string;
  name: string;
  kind: string;
  device_id: number | null;
  device_name: string;
  enabled: boolean;
  keep: boolean;
  paused: boolean;
  kept: boolean;
}

export interface MembershipDowngrade {
  tier: string;
  tier_name: string;
  limit_tasks: number;
  cloud_tasks: number;
  will_pause: number;
  paused_now: number;
  over_limit: boolean;
  current_period_end: number | null;
  expired_at?: number | null;
  keep_until?: number | null;
  within_keep_window?: boolean;
  /** 到期后回落的档位与影响（旧服务端不返回） */
  expiry_tier?: string;
  expiry_tier_name?: string;
  expiry_limit_tasks?: number;
  expiry_limit_accounts?: number;
  expiry_limit_runs?: number;
  /** 按当前任务与保留顺序，到期后会被暂停的任务数 */
  expiry_will_pause?: number;
  expiry_accounts?: number;
  /** 到期后超出上限的账号数（超额账号不删除，只是不能再新增） */
  expiry_affected_accounts?: number;
  tasks: DowngradeTask[];
}

export interface MembershipKeepResult {
  ok: boolean;
  kept: number;
  paused: number;
  state: MembershipDowngrade | null;
}

export interface MembershipNotice {
  id: number;
  kind: string;
  title: string;
  body: string;
  created_at: number;
  read_at: number | null;
}

export interface MembershipNoticePage {
  notices: MembershipNotice[];
  unread: number;
}

/** 用户申诉 / 退款申请（`/api/app/billing/appeals`）。 */
export interface BillingAppeal {
  id: number;
  /** not_credited（已付款未到账）| refund_request（退款申请） */
  kind: string;
  order_no: string;
  trade_no: string;
  paid_at: string;
  reason: string;
  /** 退款申请是否在 7 天未使用窗口内 */
  eligible: boolean;
  /** pending | resolved | rejected */
  status: string;
  admin_note: string;
  refund_no: string;
  created_at: number;
  updated_at: number;
  resolved_at: number;
}

export interface AdminBillingAppeal extends BillingAppeal {
  tenant_id: number;
  email: string;
}

export interface RefundEligibility {
  eligible: boolean;
  reason: string;
}

export interface MembershipPeriod {
  tier: string;
  tier_name: string;
  starts_at: number;
  ends_at: number;
  source: string;
  pending: boolean;
}

/** 兑换码确认页里的待生效区间（方案 §3.13）。 */
export interface PendingPeriod {
  tier: string;
  tier_name: string;
  starts_at: number;
  ends_at: number;
  source: string;
}

export interface RedeemPreview {
  tier: string;
  name: string;
  subtitle: string;
  months: number;
  days: number;
  add_days: number;
  current_period_end: number | null;
  /** 本次权益开始生效时间（排队时为队列末端；旧服务端无此字段） */
  start_at?: number;
  new_period_end: number;
  /** 兑换后待生效区间（含本次段；旧服务端无此字段） */
  pending_periods?: PendingPeriod[];
  already_redeemed: boolean;
}

/** 一条日终对账记录（`/api/app/admin/billing/daily-close`）。 */
export interface AdminDailyClose {
  day: string;
  checked_at: number;
  fetched: number;
  paid: number;
  unmatched: number;
  pending_orders: number;
  unsettled_paid: number;
  open_unmatched: number;
  alipay_checked: boolean;
  alerts: string;
  created_at: number;
  /** P3-2：失败重试次数与状态 done|failed|skipped */
  attempts?: number;
  status?: string;
}


/** 推荐关系记录（`GET /api/app/referrals`）。 */
export interface ReferralRelation {
  id: number;
  invitee: string;
  status: string;
  achievement_by: string;
  achieved_at: number | null;
  reward_tier: string;
  reward_days: number;
  monthly_limit: number;
  reward_status: string;
  reward_start_at: number | null;
  reward_end_at: number | null;
  risk_status: string;
  risk_reason: string;
  rule_version: string;
  created_at: number;
}

/** 推荐规则（绑定时锁定到每条关系上）。 */
export interface ReferralRule {
  version: string;
  tier: string;
  tier_name: string;
  days: number;
  monthly_limit: number;
  month_timezone?: string;
  condition?: string;
  valid_for?: string;
  same_ip_hint_count?: number;
}

/** 我的推荐页数据（`GET /api/app/referrals`）。 */
export interface ReferralSummary {
  enabled: boolean;
  eligible: boolean;
  reason: string;
  flagged: boolean;
  flag_reason: string;
  appealed_at: number;
  appeal_note: string;
  code: string | null;
  link: string | null;
  rule: ReferralRule;
  stats: {
    invited: number;
    pending: number;
    achieved: number;
    rewarded: number;
    rewarded_this_month: number;
    remaining_this_month: number;
    total_reward_days: number;
  };
  relations: ReferralRelation[];
  month_start: number;
  month_end: number;
}

/** 管理端推荐运营视图（`GET /api/app/admin/referrals`）。 */
export interface AdminReferralRelation extends ReferralRelation {
  inviter_id: number;
  inviter: string;
  invitee_id: number;
  invitee: string;
  signup_ip_hint: boolean;
  same_ip_count: number;
}

export interface AdminReferralFlag {
  tenant_id: number;
  email: string;
  reason: string;
  updated_at: number;
  appealed_at: number;
  appeal_note: string;
  operator: string;
}

export interface AdminReferralOverview {
  rule: ReferralRule;
  stats: {
    total: number;
    pending: number;
    achieved: number;
    granted: number;
    limit_reached: number;
    blocked: number;
    revoked: number;
    total_reward_days: number;
  };
  relations: AdminReferralRelation[];
  flags: AdminReferralFlag[];
}

/** 系统故障事件（方案 §3.12）。 */
export interface ServiceIncident {
  id: number;
  title: string;
  scope: string;
  started_at: number;
  ended_at: number;
  root_cause: string;
  recovery_note: string;
  owner: string;
  public_note: string;
  internal_note: string;
  status: string;
  policy: string;
  created_by: string;
  created_at: number;
  updated_at: number;
  hint?: string;
  batch_count?: number;
}

export interface ServiceIncidentBatchStats {
  total: number;
  granted: number;
  failed: number;
  pending: number;
  notified: number;
  unread: number;
}

export interface ServiceIncidentBatch {
  id: number;
  incident_id: number;
  batch_key: string;
  tier: string;
  days: number;
  months: number;
  scope: string;
  public_note: string;
  reason: string;
  summary: string;
  policy_version: string;
  status: string;
  created_by: string;
  created_at: number;
  updated_at: number;
  stats: ServiceIncidentBatchStats;
}

export interface ServiceIncidentRecipient {
  id: number;
  tenant_id: number;
  email: string;
  affected_tier: string;
  status: "pending" | "granted" | "failed";
  error: string;
  attempts: number;
  starts_at: number;
  ends_at: number;
  notified_at: number;
  read_at: number | null;
  unread: boolean;
}

export interface ServiceIncidentBatchDetail extends Omit<ServiceIncidentBatch, "stats"> {
  stats: ServiceIncidentBatchStats;
  needs_confirm: boolean;
  incident: ServiceIncident | null;
  recipients: ServiceIncidentRecipient[];
}

export interface ServiceIncidentScopeOption {
  id: string;
  label: string;
  hint: string;
}

export interface ServiceIncidentOverview {
  incidents: ServiceIncident[];
  batches: ServiceIncidentBatch[];
  scopes: ServiceIncidentScopeOption[];
}

export interface ServiceIncidentCandidate {
  tenant_id: number;
  email: string;
  tier: string;
  suggested_tier: string;
  basis: string;
  evidence: number;
}

export interface ServiceIncidentCandidates {
  window: { started_at: number; ended_at: number; device_pad_secs: number };
  basis: string[];
  total: number;
  groups: { tier: string; tier_name: string; count: number }[];
  candidates: ServiceIncidentCandidate[];
  summary: string;
}

export interface MyCompensation {
  batch_id: number;
  batch_key: string;
  incident_title: string;
  tier: string;
  tier_name: string;
  days: number;
  months: number;
  ends_at: number;
  notified_at: number;
  unread: boolean;
}

export interface AdminBillingOrder {
  order_no: string;
  tenant_id: number;
  email: string;
  tier: string;
  tier_name: string;
  tier_subtitle: string;
  months: number;
  list_price_cents: number;
  pay_cents: number;
  price_kind: string;
  price_version?: string;
  status: string;
  pay_trade_no: string;
  created_at: number;
  paid_at: number | null;
  paid_cents?: number;
  topup_cents?: number;
  topup_expires_at?: number | null;
  overpay_cents?: number;
  claim_count?: number;
  partial_deadline?: number | null;
  closed_at?: number | null;
  close_reason?: string;
}

/** 退款任务（P3-5/6，`GET /api/app/admin/billing/refunds`）。 */
export interface AdminRefund {
  refund_no: string;
  order_no: string;
  tenant_id: number;
  amount_cents: number;
  channel_refund_no: string;
  status: string;
  note: string;
  operator: string;
  /** manual | claim_revoke | partial_closed | duplicate */
  source: string;
  trade_no: string;
  created_at: number;
  resolved_at: number | null;
}

/** 运营任务（P3-6，`GET /api/app/admin/billing/tasks`）。 */
export interface AdminOpsTask {
  id: number;
  /** unmatched | partial | refund | daily_close */
  kind: string;
  ref_no: string;
  priority: number;
  status: string;
  suggestion: string;
  due_at: number;
  created_at: number;
  updated_at: number;
  resolved_by: string;
  resolved_at: number | null;
}

/** 支付健康指标（P3-6，`GET /api/app/admin/billing/metrics`）。 */
export interface BillingOpsMetrics {
  unmatched_pending: number;
  unmatched_pending_24h: number;
  partial_open: number;
  closed_refund_due: number;
  refunds_pending: number;
  refunds_pending_amount_cents: number;
  daily_close_failed: number;
  tasks_open: number;
  tasks_overdue: number;
  paid_orders_24h: number;
  unmatched_empty_payer_7d: number;
}

export interface AdminOrderPayment {
  id: number;
  order_no: string;
  trade_no: string;
  amount_cents: number;
  kind: "claim" | "topup" | "manual" | string;
  payer_account: string;
  paid_at: number;
  operator: string;
  note: string;
  created_at: number;
  released_at: number | null;
}

export interface AdminUnmatchedTxn {
  id: number;
  trade_no: string;
  amount_cents: number;
  trans_dt: string;
  other_account: string;
  type_tag: string;
  reason: string;
  status: string;
  linked_order_no: string | null;
  note: string;
  created_at: number;
  resolved_by?: string;
  suggested_order_no?: string;
}

export interface AdminMembershipCode {
  id: string;
  batch: string;
  batch_id?: number;
  allowed_tenant_id?: number | null;
  tier: string;
  days: number;
  months: number;
  expires_at: number;
  status: string;
  note: string;
  created_at: number;
  used_at: number | null;
  used_by: number | null;
}

/** 兑换码批次（方案 §3.13）：备注、指定用户、每人次数与累计天数上限。 */
export interface AdminMembershipCodeBatch {
  id: number;
  batch_key: string;
  tier: string;
  tier_name: string;
  days: number;
  months: number;
  total_count: number;
  expires_at: number;
  note: string;
  allowed_tenant_id: number | null;
  allowed_email: string;
  per_user_limit: number;
  user_days_cap: number;
  status: string;
  disabled_at: number;
  disabled_by: string;
  disabled_note: string;
  created_by: string;
  created_at: number;
  used: number;
  unused: number;
  disabled_codes: number;
}

export interface AdminCodeBatchRedemption {
  code_id: string;
  tenant_id: number;
  email: string;
  days: number;
  natural_days: number;
  redeemed_at: number;
}

export interface AdminCodeBatchDetail {
  batch: AdminMembershipCodeBatch;
  codes: AdminMembershipCode[];
  redemptions: AdminCodeBatchRedemption[];
}

/** 权益计算观察模式（方案 §11 第一阶段）：按天与配额项汇总的新旧额度差异。 */
export interface AdminShadowDiffRow {
  day: string;
  scope: string;
  old_limit: number;
  new_limit: number;
  tenants: number;
  tightened: number;
  loosened: number;
}

export interface AdminShadowDiffSummary {
  enabled: boolean;
  window_days: number;
  from_day: string;
  summary: { tenants: number; tighten_tenants: number; records: number };
  diffs: AdminShadowDiffRow[];
}

export interface CloudAdminStats {
  installs?: {
    enabled: boolean; active: number; guest: number; unknown: number; automatic: number;
    ratio: string; week: number; month: number; platforms: string; versions: string;
    days: { day: string; active: number; height: number }[];
  } | null;
  tenants: number; active_tenants: number; new_tenants_7d: number;
  devices: number; active_devices_24h: number; cloud_tasks: number;
  runs_today: number; runs_7d: number; successful_runs_7d: number;
  failed_runs_7d: number; attention_runs_7d: number; due_jobs: number;
  oldest_due_seconds: number; failed_notifications: number;
}

export interface CloudAdminDay {
  day: string; tenants: number; runs: number; successful_runs: number; failed_runs: number;
}

export interface CloudAdminWorker {
  name: string;
  /** 服务端附带的中文名称；旧服务端不返回。 */
  label?: string;
  up: boolean; restarts: number; errors: number; last_poll_seconds: number | null;
}

export interface CloudAdminInvite {
  code: string;
  url: string;
  expires_in_days: number;
}

export interface CloudAdminRotate {
  rotated: number;
  key_version: number;
}

/** 更新阶段。与后端 UpdateState.phase 一一对应。 */
export type UpdatePhase =
  | "idle"
  | "checking"
  | "available"
  | "downloading"
  | "verifying"
  | "staged"
  | "ready"
  | "installing"
  | "error";

export interface UpdateInfo {
  packageId?: string;
  version: string;
  currentVersion: string;
  body: string | null;
  date: string | null;
}

/** 后端强制更新判定；非 null 即当前版本低于最低支持版本。 */
export interface ForceUpdatePolicy {
  mandatory?: boolean;
  latestVersion?: string;
  graceUntil?: string;
  expiresAt?: string;
  message: string;
  min: string;
  currentVersion?: string;
  /** network / cache，仅排查用 */
  source?: string;
}

/** 后端序列化为 camelCase，字段名必须完全一致，否则会静默变成 undefined。 */
export interface UpdateState {
  phase: UpdatePhase;
  info: UpdateInfo | null;
  downloaded: number;
  total: number;
  /** 是否命中磁盘缓存（重启后恢复的「已下载待安装」，不必再下载） */
  cached: boolean;
  automatic?: boolean;
  offline?: boolean;
  error: string | null;
  errorKind: string | null;
  errorSource?: "check" | "download" | "install" | null;
}

/**
 * 安装前预检：现在有没有任务在跑。
 *
 * 与后端 `update_activity` 同形。`state` 为 `idle` 时 `task` 是空串。
 * 分类码与 `BUSY:` 错误里的那套完全一致，前端不必维护两份映射。
 */
export interface UpdateActivity {
  id?: string;
  state: "idle" | "zepp" | "checkin" | "bind" | "other";
  task: string;
}
