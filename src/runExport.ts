import type { AccountResult, CheckinOutcome, CheckinResult, RunRecord } from "./api";

export type RunExportFormat = "csv" | "json";

/** 导出投影里的一条账号结果（白名单字段，不含任何内部字段）。 */
interface AccountRow {
  user: string;
  success: boolean;
  step: number | null;
  cloud_step: number | null;
  device: string;
  message: string;
  elapsed_ms: number;
  skipped: boolean;
}

/** 导出投影里的一条签到结果。 */
interface CheckinRow {
  site: string;
  account: string;
  business_day: string;
  outcome: CheckinOutcome;
  elapsed_ms: number;
  retry_after: number | null;
}

/** 导出投影：只保留展示需要的字段，导出文件不含凭据、令牌、密码、本机路径等敏感信息。 */
interface ExportRun {
  id: string;
  time: string;
  trigger: string;
  task_id: string;
  task_name: string;
  success: number;
  failed: number;
  results: AccountRow[];
  checkin: CheckinRow | null;
  system_event: { level: "error" | "info"; category: string; detail: string } | null;
}

function projectResult(r: AccountResult): AccountRow {
  return {
    user: r.user ?? "",
    success: Boolean(r.success),
    step: r.step ?? null,
    cloud_step: r.cloud_step ?? null,
    device: r.device ?? "",
    message: r.message ?? "",
    elapsed_ms: Number(r.elapsed_ms) || 0,
    skipped: Boolean(r.skipped),
  };
}

function projectCheckin(c: CheckinResult | null | undefined): CheckinRow | null {
  if (!c) return null;
  return {
    site: c.site ?? "",
    account: c.account ?? "",
    business_day: c.business_day ?? "",
    outcome: c.outcome ?? { code: "unconfirmed", detail: "" },
    elapsed_ms: Number(c.elapsed_ms) || 0,
    retry_after: c.retry_after ?? null,
  };
}

/** 把运行记录投影成可安全导出的结构（白名单，不展开原始对象的未知字段）。 */
export function projectRuns(logs: RunRecord[]): ExportRun[] {
  return logs.map((r) => ({
    id: r.id ?? "",
    time: r.time ?? "",
    trigger: r.trigger ?? "",
    task_id: r.task_id ?? "",
    task_name: r.task_name ?? "",
    success: Number(r.success) || 0,
    failed: Number(r.failed) || 0,
    results: (r.results ?? []).map(projectResult),
    checkin: projectCheckin(r.checkin),
    system_event: r.system_event ? { level: r.system_event.level, category: r.system_event.category, detail: r.system_event.detail } : null,
  }));
}

function csvCell(value: unknown): string {
  const text = value == null ? "" : String(value);
  // 防止表格公式注入：以 = + - @ 开头的文本前置单引号
  const safe = /^[=+\-@]/.test(text) ? `'${text}` : text;
  return /[",\r\n]/.test(safe) ? `"${safe.replace(/"/g, '""')}"` : safe;
}

/** 导出行明细 CSV（一行 = 一个账号结果或一条签到结果）。 */
export function runsToCsv(logs: RunRecord[]): string {
  const header = [
    "时间",
    "任务",
    "触发方式",
    "类型",
    "账号",
    "设备",
    "结果",
    "写入步数",
    "云端步数",
    "耗时(毫秒)",
    "详情",
  ];
  const rows: string[][] = [];
  for (const run of projectRuns(logs)) {
    if (run.system_event) {
      rows.push([run.time, run.task_name, run.trigger, "云端系统事件", "", "", run.system_event.category, "", "", "", run.system_event.detail]);
      continue;
    }
    if (run.checkin) {
      const c = run.checkin;
      rows.push([
        run.time,
        run.task_name,
        run.trigger,
        `签到 · ${c.site}`,
        c.account,
        "",
        checkinLabel(c),
        "",
        "",
        String(c.elapsed_ms),
        `${c.outcome.code}${c.retry_after != null ? ` · 限流等待 ${c.retry_after}s` : ""}`,
      ]);
      continue;
    }
    for (const r of run.results) {
      rows.push([
        run.time,
        run.task_name,
        run.trigger,
        "刷步",
        r.user,
        r.device,
        r.skipped ? "已跳过" : r.success ? "成功" : "失败",
        r.step == null ? "" : String(r.step),
        r.cloud_step == null ? "" : String(r.cloud_step),
        String(r.elapsed_ms),
        r.message,
      ]);
    }
  }
  return [header, ...rows].map((cols) => cols.map(csvCell).join(",")).join("\r\n") + "\r\n";
}

function checkinLabel(c: CheckinRow): string {
  switch (c.outcome.code) {
    case "checked-in":
      return "签到成功";
    case "already-checked-in":
      return "今日已签到";
    case "skipped":
      return "已跳过";
    case "deferred":
      return "已延后";
    case "user-action-required":
    case "user-confirmed":
      return "需人工确认";
    case "needs-verification":
      return "待核实";
    case "needs-auth":
      return "需要重新授权";
    case "site-rejected":
      return "站点拒绝";
    case "refused":
      return "未执行";
    case "retryable":
      return "可重试";
    default:
      return "结果未知";
  }
}

/** 导出 JSON（白名单投影后的记录数组）。 */
export function runsToJson(logs: RunRecord[]): string {
  return JSON.stringify(projectRuns(logs), null, 2);
}

/** 按格式生成导出文本：CSV 或 JSON。 */
export function exportRuns(logs: RunRecord[], format: RunExportFormat): string {
  return format === "csv" ? runsToCsv(logs) : runsToJson(logs);
}
