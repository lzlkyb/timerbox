import { CalendarClock, History, Monitor, Moon, Settings2, Sun, UsersRound } from "lucide-react";
import type { AccountResult, AppConfig, CheckinResult } from "../api";

export const DEFAULT_CFG: AppConfig = {
  schema: 2,
  accounts: [],
  tasks: [],
  sleep_gap_secs: 15,
  autostart: true,
  site_connections: [],
};

export const VIEWS = [
  { id: "plan", label: "计划", icon: CalendarClock },
  { id: "accounts", label: "账号", icon: UsersRound },
  { id: "logs", label: "执行日志", icon: History },
  { id: "settings", label: "设置", icon: Settings2 },
] as const;
export type View = (typeof VIEWS)[number]["id"];

export const THEME_ICONS = { system: Monitor, light: Sun, dark: Moon };

export interface LiveResult {
  task_id: string;
  task_name?: string;
  trigger: string;
  success: number;
  failed: number;
  results: AccountResult[];
  message?: string;
  /** 站点签到任务的结论 */
  checkin?: CheckinResult | null;
}

/**
 * 签到绑定表单里选好的站点与登录方式。
 * `task` 有值：从任务卡片的「绑定账号」进来，绑定后把那个任务指向新授权；
 * 没有值：新建签到任务。
 */
export interface NewCheckin {
  template: string;
  method: string;
  task?: string;
  /** 站点入口：站点公布了备用域名时才需要选；不选用主域名 */
  origin?: string;
}
