import { maskUser } from "./api/helpers";
import type {
  Account,
  CheckinKind,
  CheckinOutcome,
  CheckinResult,
  SiteCheckinTask,
  SiteConnection,
  SiteTemplate,
  TaskConfig,
} from "./api";

/** 结论对应的展示色调：成功 / 需要注意 / 无需打扰 */
export type CheckinTone = "ok" | "warn" | "muted";

/** 探测认出的签到方式，一句人话。 */
export const CHECKIN_KIND_LABEL: Record<CheckinKind, string> = {
  independent: "页面上有独立的签到按钮，签完可以回查",
  "on-login": "退出后重新登录即签到",
  none: "没有可用的签到",
};

const LABEL: Record<CheckinOutcome["code"], string> = {
  "user-action-required": "待手动签到",
  "user-confirmed": "用户确认完成",
  deferred: "已延后",
  "checked-in": "签到成功",
  "already-checked-in": "已签到",
  unconfirmed: "签到待确认",
  skipped: "已跳过",
  "needs-verification": "结果待核实",
  "needs-auth": "需要重新授权",
  "site-rejected": "站点异常",
  refused: "站点拒绝",
  retryable: "失败，稍后重试",
};

/** 短结论。文案与后端 `CheckinOutcome::label` 一致：日志、通知、界面说同一句话。 */
export function checkinLabel(o: CheckinOutcome): string {
  return LABEL[o.code];
}

/** 结论携带的原因或证据。字段名随结论不同，这里抹平。 */
export function checkinDetail(o: CheckinOutcome): string {
  switch (o.code) {
    case "checked-in":
      return o.receipt;
    case "already-checked-in":
      return o.evidence;
    case "skipped":
    case "needs-auth":
      return o.reason;
    default:
      return o.detail;
  }
}

export function checkinMessage(o: CheckinOutcome): string {
  return `${checkinLabel(o)} · ${checkinDetail(o)}`;
}

/** 站点入口显示成主机名：下拉框里只需要让人认出是哪个域名。 */
export function hostOf(origin: string): string {
  try {
    return new URL(origin).hostname;
  } catch {
    return origin;
  }
}

/** 站点限流时要求的最短等待，一句人话；没有限流就是 null。 */
export function retryText(r: CheckinResult): string | null {
  const s = r.retry_after;
  if (!s || s <= 0) return null;
  return s >= 60 ? `站点要求至少等 ${Math.ceil(s / 60)} 分钟` : `站点要求至少等 ${s} 秒`;
}

/** 与后端 `is_success` / `is_failure` 同一口径：
 *  待确认与已跳过既不算成功也不算失败，不打扰用户。 */
export function checkinTone(o: CheckinOutcome): CheckinTone {
  if (o.code === "checked-in" || o.code === "already-checked-in") return "ok";
  if (o.code === "deferred" || o.code === "user-confirmed" || o.code === "user-action-required") return "muted";
  if (o.code === "unconfirmed" || o.code === "skipped") return "muted";
  return "warn";
}

/** 签到任务此刻的授权状况：决定卡片上的标签与可用操作。 */
export type CheckinAuth =
  | { state: "bound"; connection: SiteConnection }
  | { state: "reauth"; connection: SiteConnection }
  | { state: "unbound" };

export function checkinAuth(
  task: SiteCheckinTask,
  connections: SiteConnection[],
): CheckinAuth {
  const connection = connections.find((c) => c.id === task.connection);
  // 没有授权记录：从未绑定，或者绑定之后被解绑
  if (!connection) return { state: "unbound" };
  // 授权被标记失效，或这个任务正因为该授权被系统暂停
  if (connection.auth_state !== "ok" || connection.paused_tasks.includes(task.id)) {
    return { state: "reauth", connection };
  }
  return { state: "bound", connection };
}

// 与后端批量预览共用的验收规则。AgentRouter 绑定后即按计划自动重登并核对流水
// （站内登录只读核验）；其他站点仍需跨日验收才进入定时。
export function siteVerification(task: TaskConfig, auth: CheckinAuth | null) {
  const template = task.kind === "site-checkin" ? task.template : null;
  const assisted = template === "jianzhile.assisted";
  const agentrouter = template === "agentrouter.daily-login";
  const siteAudit = agentrouter && auth?.state === "bound" && auth.connection.login_method === "site";
  const pending = !task.cloud && !assisted && !agentrouter && auth?.state === "bound" && !auth.connection.verification?.verified_day;
  return { assisted, siteAudit, pending };
}

/** 刷步任务绑定的账号此刻是什么状态。每条刷步任务只绑定一个账号。 */
export type ZeppAccountState =
  | { state: "bound"; account: Account }
  | { state: "disabled"; account: Account }
  | { state: "missing" }
  | { state: "unbound" };

export function zeppAccountState(
  task: TaskConfig,
  accounts: Account[],
): ZeppAccountState | null {
  if (task.kind !== "zepp-step") return null;
  const id = (task.account_id ?? "").trim();
  if (!id) return { state: "unbound" };
  const account = accounts.find((a) => a.id === id);
  if (!account) return { state: "missing" };
  if (!account.enabled) return { state: "disabled", account };
  return { state: "bound", account };
}

/** 刷步任务卡上的账号标签：脱敏账号，或说明为什么用不了。 */
export function zeppAccountLabel(task: TaskConfig, accounts: Account[]): string {
  const state = zeppAccountState(task, accounts);
  if (!state) return "";
  switch (state.state) {
    case "bound":
      return maskUser(state.account.user);
    case "disabled":
      return `${maskUser(state.account.user)}（已停用）`;
    case "missing":
      return "账号已不存在";
    case "unbound":
      return "未绑定账号";
  }
}

/**
 * 回执归属比较用的账号名：停用仍是同一个账号，不能带「（已停用）」后缀去和历史回执比，
 * 否则同一个账号的最近结果会被当成「历史账号记录」。缺失或未绑定时用展示标签，
 * 让旧回执明确显示为历史记录。
 */
export function zeppResultAccount(task: TaskConfig, accounts: Account[]): string | undefined {
  const state = zeppAccountState(task, accounts);
  if (!state) return undefined;
  if (state.state === "bound" || state.state === "disabled") {
    return maskUser(state.account.user);
  }
  return zeppAccountLabel(task, accounts);
}

/** 由云端执行的任务不在这台电脑上跑：「执行」按钮的说明，也是「全部执行一次」跳过它的原因 */
const CLOUD_RUN_REASON = "这个任务由云端执行，不会在这台电脑上运行";

/**
 * 「执行」是否可用。刷步任务绑定的账号要存在且启用，签到要有可用的站点授权 ——
 * 授权失效时再执行只会再撞一次登录页。由云端执行的任务不在这台电脑上不跑。
 */
export function taskCanRun(
  task: TaskConfig,
  accounts: Account[],
  connections: SiteConnection[],
): boolean {
  if (!task.enabled) return false;
  if (task.cloud) return false;
  if (task.kind === "site-checkin") return checkinAuth(task, connections).state === "bound";
  if (task.kind === "manual-checkin" || task.kind === "daily-checkin") return true;
  return zeppAccountState(task, accounts)?.state === "bound";
}

/** 不能执行时给用户看的原因；不需要解释（比如任务已暂停）时为 null。 */
export function runBlockReason(
  task: TaskConfig,
  accounts: Account[],
  connections: SiteConnection[],
): string | null {
  if (!task.enabled) return null;
  if (task.cloud) return CLOUD_RUN_REASON;
  if (task.kind === "site-checkin") {
    const auth = checkinAuth(task, connections);
    if (auth.state === "unbound") return "先绑定站点账号";
    if (auth.state === "reauth") return "重新授权后才能执行";
    return null;
  }
  if (task.kind === "manual-checkin" || task.kind === "daily-checkin") return null;
  switch (zeppAccountState(task, accounts)?.state) {
    case "bound":
      return null;
    case "unbound":
      return "先给任务选择一个账号";
    case "missing":
      return "绑定的账号已不存在，请重新选择账号";
    case "disabled":
      return "绑定的账号已停用，请启用或改选账号";
    default:
      return null;
  }
}

/**
 * 这个任务此刻能不能由云端执行；不能时返回原因。与后端 `cloud_blocker` 是同一套规则、
 * 同一句话（任务卡原样显示它，后端仍是最终判定，尤其是密码是否为空前端看不到）：
 * - 刷步：任务必须绑定一个存在且启用的账号，且同一账号只能有一条云端刷步任务；
 * - 站点签到：云端没有浏览器，只有「独立签到接口 + 能回查状态」的站点靠接口就能完成。
 *
 * 不看任务是否启用、授权是否还在，与后端口径一致。
 */
export function cloudBlockReason(
  task: TaskConfig,
  accounts: Account[],
  tasks: TaskConfig[],
  templates: SiteTemplate[],
): string | null {
  if (task.kind === "manual-checkin") {
    return "签到提醒仅在本机执行，需要你手动完成签到";
  }
  if (task.kind === "daily-checkin") return null;
  if (task.kind === "zepp-step") {
    const state = zeppAccountState(task, accounts);
    if (state?.state === "unbound") return "刷步任务还没有绑定账号，请先编辑任务选择账号";
    if (state?.state === "missing") return "刷步任务绑定的账号已不存在，请重新编辑任务选择账号";
    if (state?.state === "disabled") {
      return `刷步任务绑定的账号 ${maskUser(state.account.user)} 已停用`;
    }
    const id = (task.account_id ?? "").trim();
    const duplicate = tasks.some(
      (other) =>
        other.id !== task.id &&
        other.cloud &&
        other.kind === "zepp-step" &&
        (other.account_id ?? "").trim() === id,
    );
    return duplicate ? "这个账号已经有一条由云端执行的刷步任务" : null;
  }
  // 自行添加的站点模板存在配置里，所以只认后端给的模板列表
  const tpl = templates.find((t) => t.id === task.template);
  if (!tpl) return `找不到「${task.name}」的签到模板，无法由云端执行`;
  if (tpl.id === "jianzhile.assisted" || tpl.id === "seekai.daily-checkin") {
    return tpl.label + " 当前仅支持本机试用";
  }
  if (!("Click" in tpl.action)) {
    return `「${tpl.label}」靠「退出后重新登录」签到，必须在浏览器里完成，暂不支持由云端执行`;
  }
  const statusApi = tpl.action.Click?.status?.api;
  if (typeof statusApi === "string" && statusApi.trim() !== "") return null;
  return `「${tpl.label}」没有签到状态查询接口，云端无法确认结果，暂不支持由云端执行`;
}
