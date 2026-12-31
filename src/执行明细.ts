import type { AccountResult, CheckinResult, LastRun, RunRecord } from "./api";
import { checkinLabel, checkinTone } from "./checkin";

const numbers = new Intl.NumberFormat("zh-CN", { maximumSignificantDigits: 17 });
const fmt = (n: number) => numbers.format(n);
// 积分余额是浮点求和，与云端 fmt_credit 一致：最多两位小数，去掉多余的 0（100 不显示成 100.00）。
const creditNumbers = new Intl.NumberFormat("zh-CN", { maximumFractionDigits: 2 });
export const creditText = (value: number) => creditNumbers.format(Math.round(value * 100) / 100);
// 美元金额统一两位小数（与站点后台和官方显示一致），不暴露微单位换算精度。
const usdNumbers = new Intl.NumberFormat("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
export const dollarText = (value: number) => "$" + usdNumbers.format(value);
const join = (parts: (string | null | undefined | false)[]) => parts.filter(Boolean).join(" · ");
const stamp = (at?: string | null) => at ? "（" + at + "）" : "";
const count = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

function change(label: string, before: number, after: number, unit: string) {
  return label + (after < before ? "净减 " : "净增 ") + fmt(Math.abs(after - before)) + " " + unit;
}

// 旧云端把待核实的刷步计入 failed，回执文本是旧日志保留的唯一判据。
export function uncertainStep(row: AccountResult) {
  return !row.success && row.message.startsWith("结果待核实");
}

/** 按任务规则跳过（已达上限 / 目标已达成 / 最小间隔未到）：不算失败，也不算待核实。 */
export function skippedStep(row: AccountResult) {
  return row.skipped === true || (!row.success && row.message.startsWith("已跳过："));
}

export function stepText(row: AccountResult, full = false) {
  if (uncertainStep(row) || skippedStep(row)) return "";
  const { reading, step, cloud_step: after } = row;
  const before = reading?.before;
  const target = count(step) ? fmt(step) + " 步" : "";
  if (!count(after) && row.success && target) return "已提交 " + target + " · 未校验";
  const day = reading?.business_day;
  const sameDay = day?.length === 10 && reading?.before_at?.slice(0, 10) === day && reading.after_at?.slice(0, 10) === day;
  const prior = count(before) ? "执行前 " + fmt(before) + " 步" : reading?.before_error ? "前值读取失败" : "当日无前值";
  return join([
    full && reading?.before_at && prior + stamp(reading.before_at),
    (full || !row.success) && target && "目标 " + target,
    count(after) && (full ? "回读 " : "当日 ") + fmt(after) + " 步" + (full ? stamp(reading?.after_at) : ""),
    count(before) && count(after) && (sameDay ? change("本次", before, after, "步") : "跨日或日期不明，未计算变化"),
    !row.success && target && (count(after) ? "回读不符" : reading && !reading.after_at ? "提交失败" : "回读失败"),
  ]);
}

export function nativeBalance(b?: CheckinResult["balance"]) {
  const valid = (n?: number | null): n is number => typeof n === "number" && Number.isFinite(n) && n >= 0;
  if (valid(b?.remaining_quota)) return creditText(b.remaining_quota) + " 额度";
  if (valid(b?.available_magicubes)) return creditText(b.available_magicubes) + " 魔粒";
  return null;
}

export function balanceText(result: CheckinResult, full = false) {
  const b = result.balance;
  const before = b?.before?.quota;
  const after = b?.after?.quota;
  if (b && ["agentrouter.daily-login", "agentrouter-audit-checkin", "agentrouter-claim-checkin"].includes(result.template_id)) {
    const amount = b.today_usd;
    const total = (label: string, value?: number | null) =>
      full && typeof value === "number" && Number.isFinite(value) && value >= 0 && label + dollarText(value);
    const unit = b.after?.per_unit;
    return join([
      (result.outcome.code === "checked-in" || result.outcome.code === "already-checked-in") && typeof amount === "number" && Number.isFinite(amount) && amount > 0 && "今日签到到账 " + dollarText(amount),
      total("本月签到 ", b.month_usd),
      full && count(b.used_quota) && typeof unit === "number" && unit > 0 && "累计使用 " + dollarText(b.used_quota / unit),
      total("可查流水累计 ", b.ledger_usd),
      full && count(before) && b.before && b.before.per_unit > 0 && "执行前余额 " + dollarText(before / b.before.per_unit) + stamp(b.before_at),
      full && count(before) && count(after) && typeof unit === "number" && unit > 0 && unit === b.before?.per_unit && (after >= before ? "余额净增 " : "余额净减 ") + dollarText(Math.abs(after - before) / unit),
      count(after) && typeof unit === "number" && unit > 0 && "剩余 " + dollarText(after / unit) + (full ? stamp(b.after_at) : ""),
    ]);
  }
  const claimed = result.outcome.code === "checked-in";
  // 已签到也可能是从账单查出来的（魔搭就是这种）：当日到账照样要显示。
  const signed = claimed || result.outcome.code === "already-checked-in";
  const reward = signed && !b?.delayed ? b?.reward : null;
  const hasReward = reward && Number.isFinite(reward.amount) && reward.amount >= 0 && reward.amount <= Number.MAX_SAFE_INTEGER;
  const comparable = count(before) && count(after) && b?.before?.per_unit === b?.after?.per_unit;
  const remaining = nativeBalance(b);
  const credits = b?.credits;
  const hasCredits = credits && typeof credits.remaining === "number" && Number.isFinite(credits.remaining) && credits.remaining >= 0;
  return join([
    hasReward && (claimed ? "获得 " : "今日签到到账 ") + fmt(reward.amount) + " " + reward.unit,
    claimed && !hasReward && (b?.delayed ? "积分延迟到账" : (full || !comparable) && "奖励数额未知"),
    count(before) && (full || !count(after)) && "执行前余额 " + fmt(before) + " 额度" + (full ? stamp(b?.before_at) : ""),
    comparable && (full || !hasReward) && change("余额", before, after, "额度"),
    count(after) && "剩余 " + fmt(after) + " 额度" + (full ? stamp(b?.after_at) : ""),
    hasCredits && "剩余 " + creditText(credits!.remaining) + " 积分" + (full ? stamp(credits!.at) : ""),
    remaining && (b?.available_magicubes != null ? "可用 " : "剩余 ") + remaining + (full ? stamp(b?.after_at) : ""),
    full && claimed && !count(after) && !hasCredits && !remaining && "执行后余额未获取",
  ]);
}

export function runVerdict(run: Pick<LastRun, "success" | "failed" | "results" | "checkin">) {
  if (run.checkin) {
    const { outcome } = run.checkin;
    const pending = outcome.code === "needs-verification" || outcome.code === "unconfirmed";
    const status = checkinLabel(outcome);
    return { status, pending, failed: !pending && checkinTone(outcome) === "warn",
      summary: join([status, balanceText(run.checkin)]) };
  }
  const count = run.results?.filter(uncertainStep).length ?? 0;
  const skipped = run.results?.filter(skippedStep).length ?? 0;
  const failures = Math.max(0, run.failed - count);
  const status = failures ? run.success ? "部分失败" : "失败"
    : count ? "结果待核实" : run.success ? "成功" : skipped ? "已跳过" : "无结果";
  const summary = run.results?.length === 1 ? join([status, stepText(run.results[0])])
    : join(["成功 " + run.success, "失败 " + failures, count > 0 && "待核实 " + count, skipped > 0 && "跳过 " + skipped]);
  return { status, pending: count > 0, failed: failures > 0, summary };
}

export function runSummary(run: Pick<LastRun, "success" | "failed" | "results" | "checkin">) {
  return runVerdict(run).summary;
}

// 云端补拉的旧记录可能比本地新记录更晚入库。相同时间保留日志靠前的一条。
export function latestRuns(logs: RunRecord[]) {
  const byTask = new Map<string, RunRecord>();
  let latest: RunRecord | undefined;
  for (const row of logs) {
    if (!latest || row.time > latest.time) latest = row;
    if (row.task_id && (byTask.get(row.task_id)?.time ?? "") < row.time) byTask.set(row.task_id, row);
  }
  return { latest, byTask };
}

/**
 * 刷步设备绑定状态：取最近一次执行回执里的设备名。
 * 本地回执看 `device` 与 message 里的绑定说明，云端回执看 detail 文本。
 * 没有回执或回执里看不出来时返回 unknown，不猜。
 */
export type ZeppDeviceStatus =
  | { state: "bound"; device: string; autoBound: boolean }
  | { state: "unbound" }
  | { state: "unknown" };

export function zeppDeviceStatus(
  record?: Pick<RunRecord, "results">,
  cloudDetail?: string,
): ZeppDeviceStatus {
  if (record && record.results.length > 0) {
    const row = record.results[0];
    if (row.message.includes("未绑定任何设备")) return { state: "unbound" };
    const device = (row.device ?? "").trim();
    if (device) {
      return { state: "bound", device, autoBound: row.message.includes("已自动绑定测试设备") };
    }
  }
  const detail = cloudDetail ?? "";
  if (detail.includes("未绑定任何设备")) return { state: "unbound" };
  const matched = detail.match(/设备\s+([^（·]+?)(?:（已自动绑定测试设备）|\s*·|\s*$)/);
  if (matched?.[1]?.trim()) {
    return { state: "bound", device: matched[1].trim(), autoBound: detail.includes("已自动绑定测试设备") };
  }
  return { state: "unknown" };
}
