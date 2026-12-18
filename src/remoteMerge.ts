import type { AppConfig, TaskConfig } from "./api";

/**
 * 还没提交到后端的输入，按位置记：任务卡片、账号密码框、设置页。
 * 提交（保存配置、保存密码）之后从里面拿掉。
 */
export type PendingEdits = Set<string>;

export const taskEdit = (taskId: string) => `task:${taskId}`;
export const accountEdit = (user: string) => `account:${user}`;
export const SETTINGS_EDIT = "settings";

/**
 * 后端的配置回到界面。有没提交的输入时不能整份替换。
 *
 * 定时任务跑完、绑定结束、保存失败都会重新读配置。整份替换会把用户敲到一半的
 * 任务名、步数、密码一并抹掉，而他什么也没做错。所以先把没提交的输入叠回去，
 * 其余以后端为准（签到暂停了任务、授权状态变了，这些得跟上）。
 */
export function mergeRemote(
  local: AppConfig,
  remote: AppConfig,
  pending: PendingEdits,
): AppConfig {
  if (pending.size === 0) return remote;

  const localTasks = new Map(local.tasks.map((t) => [t.id, t]));
  const tasks = remote.tasks.map((remoteTask) => {
    const mine = localTasks.get(remoteTask.id);
    // 这个任务上没有没提交的输入：整张卡片用后端的
    if (!mine || !pending.has(taskEdit(remoteTask.id))) return remoteTask;
    return keepEdits(mine, remoteTask);
  });

  const localAccounts = new Map(local.accounts.map((a) => [a.user, a]));
  const accounts = remote.accounts.map((remoteAccount) => {
    // 密码不下发：后端读回来的永远是空串，敲了一半的新密码只能从本地留
    const typed = pending.has(accountEdit(remoteAccount.user))
      ? (localAccounts.get(remoteAccount.user)?.password ?? "")
      : "";
    return typed ? { ...remoteAccount, password: typed } : remoteAccount;
  });

  return {
    ...remote,
    tasks,
    accounts,
    sleep_gap_secs: pending.has(SETTINGS_EDIT)
      ? local.sleep_gap_secs
      : remote.sleep_gap_secs,
  };
}

/** 可编辑的字段留本地的，其余（授权引用、是否启用）用后端的。 */
function keepEdits(mine: TaskConfig, remote: TaskConfig): TaskConfig {
  // 类型都变了就没什么可叠的
  if (mine.kind !== remote.kind) return remote;
  if (mine.kind === "zepp-step" && remote.kind === "zepp-step") {
    // 刷步的全部步数设置（旧字段 + 新模式/上限/回读/设备/节奏）都是本地草稿优先
    const { kind: _mk, account_id, schedule, name, cloud: _mc, enabled: _me, id: _mi, ...step } =
      mine as typeof mine & Record<string, unknown>;
    return {
      ...remote,
      ...step,
      name,
      schedule,
      account_id: account_id ?? "",
    } as TaskConfig;
  }
  return { ...remote, name: mine.name, schedule: mine.schedule };
}
