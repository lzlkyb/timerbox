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
export type TaskSpec = {
  kind: "zepp-step";
  min_step: number;
  max_step: number;
  verify: boolean;
};

export type TaskKind = TaskSpec["kind"];

export interface TaskConfig {
  id: string;
  name: string;
  enabled: boolean;
  schedule: Schedule;
  /** 与 spec 平铺（TaskSpec 用 serde flatten），这里用交叉类型还原 */
  kind: TaskSpec["kind"];
  min_step: number;
  max_step: number;
  verify: boolean;
}

/** 把平铺的 TaskConfig 收成带 kind 判别的 spec，便于按类型分支 */
export function specOf(t: TaskConfig): TaskSpec {
  switch (t.kind) {
    case "zepp-step":
      return {
        kind: "zepp-step",
        min_step: t.min_step,
        max_step: t.max_step,
        verify: t.verify,
      };
  }
}

export interface AppConfig {
  schema: number;
  accounts: Account[];
  tasks: TaskConfig[];
  sleep_gap_secs: number;
  /** 开机自启（由软件维护注册表） */
  autostart: boolean;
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
}

export interface LastRun {
  time: string;
  trigger: string;
  task_id: string;
  task_name: string;
  results: AccountResult[];
  success: number;
  failed: number;
}

/** 每个任务各自的下次执行时间 */
export interface TaskStatus {
  task_id: string;
  next_run: string;
  has_retry: boolean;
}

export interface Status {
  next_run: string;
  last: LastRun | null;
  tasks: TaskStatus[];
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
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) => invoke<void>("set_autostart", { enabled }),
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
};