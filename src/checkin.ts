import type { CheckinOutcome, SiteCheckinTask, SiteConnection, TaskConfig } from "./api";

/** 结论对应的展示色调：成功 / 需要注意 / 无需打扰 */
export type CheckinTone = "ok" | "warn" | "muted";

const LABEL: Record<CheckinOutcome["code"], string> = {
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

/** 与后端 `is_success` / `is_failure` 同一口径：
 *  待确认与已跳过既不算成功也不算失败，不打扰用户。 */
export function checkinTone(o: CheckinOutcome): CheckinTone {
  if (o.code === "checked-in" || o.code === "already-checked-in") return "ok";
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

/**
 * 「执行」是否可用。刷步要有启用的 Zepp 账号，签到要有可用的站点授权 ——
 * 授权失效时再执行只会再撞一次登录页。
 */
export function taskCanRun(
  task: TaskConfig,
  enabledAccounts: number,
  connections: SiteConnection[],
): boolean {
  if (!task.enabled) return false;
  if (task.kind === "site-checkin") return checkinAuth(task, connections).state === "bound";
  return enabledAccounts > 0;
}

/** 不能执行时给用户看的原因；不需要解释（比如任务已暂停）时为 null。 */
export function runBlockReason(
  task: TaskConfig,
  enabledAccounts: number,
  connections: SiteConnection[],
): string | null {
  if (!task.enabled) return null;
  if (task.kind === "site-checkin") {
    const auth = checkinAuth(task, connections);
    if (auth.state === "unbound") return "先绑定站点账号";
    if (auth.state === "reauth") return "重新授权后才能执行";
    return null;
  }
  return enabledAccounts === 0 ? "先添加并启用账号" : null;
}
