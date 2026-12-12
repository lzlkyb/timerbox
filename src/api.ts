import { invoke } from "@tauri-apps/api/core";

export interface Account {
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
export type TaskSpec =
  | { kind: "zepp-step"; min_step: number; max_step: number; verify: boolean }
  | { kind: "site-checkin"; template: string; connection: string };

export type TaskKind = TaskSpec["kind"];

interface TaskBase {
  id: string;
  name: string;
  enabled: boolean;
  schedule: Schedule;
}

/** 刷步任务：TaskSpec 用 serde flatten 平铺进 TaskConfig，这里用交叉类型还原 */
export type ZeppStepTask = TaskBase & Extract<TaskSpec, { kind: "zepp-step" }>;
/** 站点签到任务：引用一个站点模板与一条站点授权 */
export type SiteCheckinTask = TaskBase & Extract<TaskSpec, { kind: "site-checkin" }>;

export type TaskConfig = ZeppStepTask | SiteCheckinTask;

/**
 * 任务上可以直接改的字段。
 * 签到任务的模板与授权引用不在其中：它们只经绑定、解绑命令变更。
 */
export type TaskPatch = Partial<Pick<TaskBase, "name" | "enabled">> &
  Partial<Pick<Extract<TaskSpec, { kind: "zepp-step" }>, "min_step" | "max_step" | "verify">>;

/** 把平铺的 TaskConfig 收成带 kind 判别的 spec，便于按类型分支 */
export function specOf(t: TaskConfig): TaskSpec {
  if (t.kind === "site-checkin") {
    return { kind: t.kind, template: t.template, connection: t.connection };
  }
  return { kind: t.kind, min_step: t.min_step, max_step: t.max_step, verify: t.verify };
}

export interface AppConfig {
  schema: number;
  accounts: Account[];
  tasks: TaskConfig[];
  sleep_gap_secs: number;
  /** 开机自启（由软件维护注册表） */
  autostart: boolean;
  /** 站点授权。只经绑定/解绑命令增删；保存配置时后端以自己手里的为准 */
  site_connections: SiteConnection[];
}

export interface AccountResult {
  user: string;
  success: boolean;
  step: number | null;
  cloud_step: number | null;
  device: string;
  message: string;
  elapsed_ms: number;
  from_cache: boolean;
}

export interface RunRecord {
  id: string;
  time: string;
  trigger: string;
  /** 旧日志没有这两个字段，读进来是空串 */
  task_id: string;
  task_name: string;
  results: AccountResult[];
  success: number;
  failed: number;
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
  site: string;
  /** 脱敏账号；授权已解绑时为空串 */
  account: string;
  business_day: string;
  trigger: string;
  detail: string;
}

export interface Status {
  next_run: string;
  last: LastRun | null;
  tasks: TaskStatus[];
  /** 正在进行的账号绑定；没有时为 null */
  binding: BindProgress | null;
  /** 此刻正在执行的任务；没有时为 null。界面上的「正在执行」以它为准 */
  running: RunningTask | null;
  /** 结果待核实、还没有人确认核对过的签到 */
  unverified: UnverifiedDay[];
  /** 这次启动读配置时出的状况（读不出来、损坏留档、找回留档） */
  config_notes: string[];
  /** 配置文件读不出来：这次运行的修改不会保存 */
  config_readonly: boolean;
}

// ---------- 站点签到 ----------

/** 核验结论。`code` 是判别字段（后端 `CheckinOutcome`），kebab-case。 */
export type CheckinOutcome =
  | { code: "checked-in"; receipt: string }
  | { code: "already-checked-in"; evidence: string }
  | { code: "unconfirmed"; detail: string }
  | { code: "skipped"; reason: string }
  | { code: "needs-verification"; detail: string }
  | { code: "needs-auth"; reason: string }
  | { code: "site-rejected"; detail: string }
  | { code: "refused"; detail: string }
  | { code: "retryable"; detail: string };

/** 一次签到执行的完整结果。不含凭据：账号只有脱敏标签。 */
export interface CheckinResult {
  site: string;
  template_id: string;
  template_version: number;
  adapter_version: string;
  login_method: string;
  /** 脱敏账号 */
  account: string;
  /** 业务日（任务计划日） */
  business_day: string;
  outcome: CheckinOutcome;
  elapsed_ms: number;
}

/** 站点签到模板。只列界面用得到的字段。 */
export interface SiteTemplate {
  id: string;
  version: number;
  label: string;
  origin: string;
  /** `Relogin` 退出后重新登录即签到；`Click` 页面上有独立的签到按钮 */
  action: { Relogin?: object; Click?: object };
  methods: { id: string; label: string; verified: boolean }[];
}

/**
 * 站点授权的引用记录。不含凭据：会话在应用管理的浏览器配置目录里。
 * 这里只列界面读的字段，其余（账号标识、浏览器标识）由后端保管。
 */
export interface SiteConnection {
  id: string;
  template: string;
  login_method: string;
  /** 脱敏的账号标签 */
  account_label: string;
  /** `ok` / `needs-auth` */
  auth_state: string;
  /** 因为这个授权被系统暂停的任务 */
  paused_tasks: string[];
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
}

export const api = {
  getConfig: () => invoke<AppConfig>("get_config"),
  saveConfig: (cfg: AppConfig) => invoke<void>("save_config", { cfg }),
  /** 执行全部启用任务 */
  runNow: () => invoke<void>("run_now"),
  /** 执行单个任务 */
  runTask: (taskId: string) => invoke<void>("run_task", { taskId }),
  getStatus: () => invoke<Status>("get_status"),
  getLogs: () => invoke<RunRecord[]>("get_logs"),
  clearLogs: () => invoke<void>("clear_logs"),
  addAccount: (user: string, password: string) =>
    invoke<void>("add_account", { user, password }),
  removeAccount: (user: string) => invoke<void>("remove_account", { user }),
  /** 密码单独写入：getConfig 不回传密码，改密码只能走这条 */
  setPassword: (user: string, password: string) =>
    invoke<void>("set_password", { user, password }),
  setAccountEnabled: (user: string, enabled: boolean) =>
    invoke<void>("set_account_enabled", { user, enabled }),
  addTask: (name: string, kind: TaskKind) => invoke<string>("add_task", { name, kind }),
  removeTask: (taskId: string) => invoke<void>("remove_task", { taskId }),
  // ---------- 站点签到 ----------
  listCheckinTemplates: () => invoke<SiteTemplate[]>("list_checkin_templates"),
  /** 创建签到任务。授权必须已经存在：任务是绑定成功之后才建的。 */
  addCheckinTask: (template: string, connection: string, name = "") =>
    invoke<string>("add_checkin_task", { name, template, connection }),
  /**
   * 打开专用浏览器窗口，等用户完成站点登录。结果经 `site-bind-complete` 事件回来。
   * - `connection`：给这个已有授权重新登录（必须登录成同一个账号）
   * - `task`：绑定成功后把这个任务指向新的授权（被应用暂停的才恢复启用）
   * - `newTask`：绑定成功的同时新建一个签到任务
   */
  startSiteBind: (
    template: string,
    method: string,
    opts: { connection?: string; task?: string; newTask?: boolean } = {},
  ) =>
    invoke<void>("start_site_bind", {
      template,
      method,
      connection: opts.connection,
      task: opts.task,
      newTask: opts.newTask,
    }),
  cancelSiteBind: () => invoke<void>("cancel_site_bind"),
  /** 解除站点授权：授权记录与浏览器里的会话一并删除，引用它的任务保留 */
  unbindSiteAccount: (connection: string) =>
    invoke<void>("unbind_site_account", { connection }),
  /** 确认核对过某一天的签到：之后不再提醒 */
  acknowledgeCheckin: (key: string) => invoke<boolean>("acknowledge_checkin", { key }),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) => invoke<void>("set_autostart", { enabled }),
  logFrontendError: (message: string, stack: string) =>
    invoke<void>("log_frontend_error", { message, stack }),
  openLogFile: () => invoke<void>("open_log_file"),
  getLogPath: () => invoke<string>("get_log_path"),
  /**
   * 上报「窗口里有未提交的输入」。
   *
   * 关窗时后端据此决定销毁还是隐藏。销毁能释放整个 WebView2 进程组（约 90MB），
   * 代价是会丢掉 DOM 状态，包括用户填了一半的新增账号表单。
   */
  setWindowDirty: (dirty: boolean) => invoke<void>("set_window_dirty", { dirty }),
  // ---------- 更新 ----------
  checkUpdate: () => invoke<boolean>("check_update"),
  downloadUpdate: () => invoke<void>("download_update"),
  installUpdate: (force: boolean) => invoke<void>("install_update", { force }),
  cancelDownload: () => invoke<void>("cancel_download"),
  getUpdateState: () => invoke<UpdateState>("get_update_state"),
  getUpdatePolicy: () => invoke<ForceUpdatePolicy | null>("update_policy_verdict"),
  quitApp: () => invoke<void>("quit_app"),
};

/** 账号脱敏展示：按字符切，中文/emoji 不会切在半个字符上 */
export function maskUser(user: string): string {
  const chars = Array.from(user);
  if (chars.length <= 5) return "***";
  return `${chars.slice(0, 3).join("")}***${chars.slice(-4).join("")}`;
}

/** 任务类型 -> 展示名 */
export const KIND_LABEL: Record<TaskKind, string> = {
  "zepp-step": "刷步",
  "site-checkin": "签到",
};
// ---------- 更新 ----------

/** 更新阶段。与后端 UpdateState.phase 一一对应。 */
export type UpdatePhase =
  | "idle"
  | "checking"
  | "available"
  | "downloading"
  | "staged"
  | "installing"
  | "error";

export interface UpdateInfo {
  version: string;
  currentVersion: string;
  body: string | null;
  date: string | null;
}

/** 后端强制更新判定；非 null 即当前版本低于最低支持版本。 */
export interface ForceUpdatePolicy {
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
  error: string | null;
  errorKind: string | null;
}

/** 错误分类码 → 给用户看的说明。 */
export function updateErrorHint(kind: string | null): string {
  switch (kind) {
    case "timeout":
      return "连接超时，请检查网络后重试";
    case "network":
      return "网络不可达，请检查网络或代理设置";
    case "http":
      return "更新服务器返回异常，请稍后重试或打开发布页手动下载";
    case "manifest":
      return "更新清单格式异常，可能是发布侧配置问题";
    case "up-to-date":
      return "那个版本已经不再提供，当前安装的就是最新版本";
    case "signature":
      return "更新包签名校验失败，已阻止安装";
    case "config":
      return "更新源未配置，请检查安装包是否完整";
    case "unsupported":
      return "当前系统或架构不在支持范围";
    case "package_size":
      return "更新包大小异常，请稍后重试或手动下载";
    case "download":
      return "下载失败，可重试";
    case "install":
      return "安装器启动失败，已保留安装包，请重试或打开发布页手动安装";
    default:
      return "更新失败，请稍后重试";
  }
}

/** 下载进度百分比；总量未知时返回 null（界面显示不确定进度条）。 */
export function progressPercent(s: UpdateState): number | null {
  if (s.total <= 0) return null;
  return Math.min(100, Math.round((s.downloaded / s.total) * 100));
}

// ---------- 安装前的忙碌判定 ----------

/** 后端 `BusyKind`：安装被什么挡住了。 */
export type BusyKind = "zepp" | "checkin" | "bind" | "other";

export interface Busy {
  kind: BusyKind;
  /** 任务名；绑定时是「某站点 账号绑定」 */
  task: string;
}

const BUSY_KINDS: readonly BusyKind[] = ["zepp", "checkin", "bind", "other"];

/**
 * 解析后端的忙碌标记 `BUSY:分类:名称`。不是这个格式返回 null。
 * 分类决定「仍要更新」的后果说明，所以不能只截出名称。
 */
export function parseBusy(message: unknown): Busy | null {
  // Tauri 的命令错误是一串文字；别处抛的可能是 Error
  const text = message instanceof Error ? message.message : String(message ?? "");
  const match = /^BUSY:([a-z]+):(.+)$/.exec(text.trim());
  if (!match) return null;
  const kind = BUSY_KINDS.find((k) => k === match[1]) ?? "other";
  return { kind, task: match[2] };
}

/** 忙碌提示：在跑什么，现在安装会怎样。后果按分类说，不笼统成「中断任务」。 */
export function busyWarning(busy: Busy): { title: string; consequence: string } {
  const name = `「${busy.task}」`;
  switch (busy.kind) {
    case "zepp":
      return {
        title: `正在执行${name}`,
        consequence: "现在安装会中断这次刷步，云端步数可能只写了一半，而且不会再回读确认。",
      };
    case "checkin":
      return {
        title: `正在执行${name}`,
        consequence:
          "现在安装会让这次签到停在半截：可能已经提交，却来不及回查，结果会记成「待核实」，需要你去站点核对。",
      };
    case "bind":
      return {
        title: `正在进行${name}`,
        consequence: "现在安装会关掉登录窗口，这次绑定不会保存，需要重新登录一次。",
      };
    default:
      return {
        title: `正在执行${name}`,
        consequence: "现在安装会中断这次执行。",
      };
  }
}
