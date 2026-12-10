import { invoke } from "@tauri-apps/api/core";

export interface Account {
  user: string;
  password: string;
  enabled: boolean;
}

export interface AppConfig {
  accounts: Account[];
  min_step: number;
  max_step: number;
  run_times: string[];
  sleep_gap_secs: number;
  verify: boolean;
  /** 开机自启（由软件维护注册表） */
  autostart: boolean;
  /** 定时触发往后抖动的最大分钟数，0=准点 */
  jitter_mins: number;
  /** 允许自动执行的星期：0=周日 … 6=周六 */
  weekdays: number[];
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
  results: AccountResult[];
  success: number;
  failed: number;
}

export interface LastRun {
  time: string;
  trigger: string;
  results: AccountResult[];
  success: number;
  failed: number;
}

export interface Status {
  next_run: string;
  last: LastRun | null;
}

export const api = {
  getConfig: () => invoke<AppConfig>("get_config"),
  saveConfig: (cfg: AppConfig) => invoke<void>("save_config", { cfg }),
  runNow: () => invoke<void>("run_now"),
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
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (enabled: boolean) =>
    invoke<void>("set_autostart", { enabled }),
};

/** 账号脱敏展示：按字符切，中文/emoji 不会切在半个字符上 */
export function maskUser(user: string): string {
  const chars = Array.from(user);
  if (chars.length <= 5) return "***";
  return `${chars.slice(0, 3).join("")}***${chars.slice(-4).join("")}`;
}
