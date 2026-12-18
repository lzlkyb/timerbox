import type { AppConfig, TaskConfig } from "./api";
import {
  MAX_INC_STEP,
  MAX_JITTER_MINS,
  MAX_SEGMENTS,
  MAX_STEP_LIMIT,
  defaultStepSettings,
  formatHhmm,
  parseHhmm24,
  rampEndMinutes,
  type StepMode,
  type StepSegment,
  type StepSettings,
} from "./zeppPlan";

/** 单次执行步数上限，与后端 config::MAX_STEP_LIMIT 保持一致 */
export const STEP_LIMIT = MAX_STEP_LIMIT;
/** 账号间隔上限（秒），与后端 config::MAX_GAP_SECS 一致 */
export const GAP_LIMIT = 3_600;
/** 抖动上限（分钟），与后端 config::MAX_JITTER_MINS 一致 */
export const JITTER_LIMIT = MAX_JITTER_MINS;
/** 分时段最多几段 */
export const SEGMENT_LIMIT = MAX_SEGMENTS;

const ALL_WEEKDAYS = [0, 1, 2, 3, 4, 5, 6];
const MODES: StepMode[] = ["range", "fixed", "segments", "incremental"];

function clamp(v: number, lo: number, hi: number, fallback: number): number {
  // `Number("")` 是 0、`Number("abc")` 是 NaN，前者会静默变成合法值，
  // 所以调用方必须先判空串；这里只负责「非数字回落、超界钳制」。
  const n = Number.isFinite(v) ? Math.round(v) : fallback;
  return Math.max(lo, Math.min(hi, n));
}

function bool(v: unknown, fallback: boolean): boolean {
  return typeof v === "boolean" ? v : fallback;
}

function str(v: unknown, fallback: string): string {
  return typeof v === "string" ? v : fallback;
}

/** 分段表规范化，与后端 `sanitize_segments` 同口径：起止合法、首尾相接覆盖 00:00–24:00，否则整组丢弃。 */
export function sanitizeSegments(raw: unknown): StepSegment[] {
  if (!Array.isArray(raw)) return [];
  const out: Array<{ from: number; to: number; seg: StepSegment }> = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const r = item as Record<string, unknown>;
    const from = typeof r.from === "string" ? parseHhmm24(r.from) : null;
    const to = typeof r.to === "string" ? parseHhmm24(r.to) : null;
    if (from === null || to === null || to <= from) continue;
    let a = clamp(Number(r.min_step), 0, STEP_LIMIT, 0);
    let b = clamp(Number(r.max_step), 0, STEP_LIMIT, 0);
    if (a > b) [a, b] = [b, a];
    const seg: StepSegment = {
      from: formatHhmm(from),
      to: to === 1440 ? "24:00" : formatHhmm(to),
      min_step: a,
      max_step: b,
    };
    out.push({ from, to, seg });
  }
  out.sort((x, y) => x.from - y.from);
  let cursor = 0;
  for (const { from, to } of out) {
    if (from !== cursor) return [];
    cursor = to;
  }
  if (cursor !== 1440 || out.length > SEGMENT_LIMIT) return [];
  return out.map(({ seg }) => seg);
}

/** 规范化刷步设置（输入可以是缺新字段的旧任务，也可以是脏数据）。返回值一定字段齐全。 */
export function normalizeStepSettings(input: Partial<StepSettings> & Record<string, unknown>): StepSettings {
  const d = defaultStepSettings();
  const a = clamp(Number(input.min_step), 0, STEP_LIMIT, d.min_step);
  const b = clamp(Number(input.max_step), 0, STEP_LIMIT, d.max_step);
  const min = Math.min(a, b);
  const max = Math.max(a, b);
  const rawMode = input.step_mode;
  let mode: StepMode = MODES.includes(rawMode as StepMode) ? (rawMode as StepMode) : "range";
  // 固定步数：为 0 时沿用范围上限（与后端 sanitize 一致）
  let fixed = clamp(Number(input.fixed_step), 0, STEP_LIMIT, d.fixed_step);
  if (mode === "fixed" && fixed === 0) fixed = max > 0 ? max : d.fixed_step;
  let segments = sanitizeSegments(input.segments);
  if (mode === "segments" && segments.length === 0) mode = "range";
  const rampEndRaw = str(input.ramp_end, d.ramp_end);
  const rampEnd = rampEndMinutes(rampEndRaw) !== null ? formatHhmm(rampEndMinutes(rampEndRaw)!) : d.ramp_end;
  let incMin = clamp(Number(input.inc_min), 0, MAX_INC_STEP, d.inc_min);
  let incMax = clamp(Number(input.inc_max), 0, MAX_INC_STEP, d.inc_max);
  if (incMin > incMax) [incMin, incMax] = [incMax, incMin];
  const deviceId = str(input.device_id, "")
    .replace(/[^A-Za-z0-9]/g, "")
    .toUpperCase()
    .slice(0, 64);
  let verify = bool(input.verify, d.verify);
  // 每日递增必须知道当日现值：强制开启回读（与后端 sanitize 一致）
  if (mode === "incremental") verify = true;
  return {
    min_step: min,
    max_step: max,
    verify,
    auto_bind: bool(input.auto_bind, true),
    step_mode: mode,
    fixed_step: fixed,
    segments,
    ramp_floor_pct: clamp(Number(input.ramp_floor_pct), 30, 100, d.ramp_floor_pct),
    ramp_end: rampEnd,
    daily_cap: clamp(Number(input.daily_cap), 0, STEP_LIMIT, 0),
    inc_min: incMin,
    inc_max: incMax,
    keep_higher: bool(input.keep_higher, true),
    readback_retries: clamp(Number(input.readback_retries), 1, 5, d.readback_retries),
    readback_interval_secs: clamp(Number(input.readback_interval_secs), 1, 10, d.readback_interval_secs),
    repost_on_mismatch: bool(input.repost_on_mismatch, false),
    device_id: deviceId,
    min_gap_mins: clamp(Number(input.min_gap_mins), 0, 720, 0),
    daily_swing_pct: clamp(Number(input.daily_swing_pct), 0, 15, 0),
    daily_goal: clamp(Number(input.daily_goal), 0, STEP_LIMIT, 0),
    stagger_mins: clamp(Number(input.stagger_mins), 0, 15, 0),
  };
}

/** 把任务里所有刷步字段摊平写回（旧字段名保持原名） */
function withStep(t: TaskConfig & { kind: "zepp-step" }, step: StepSettings): TaskConfig {
  return { ...t, ...step };
}

/**
 * 保存前统一规范化，与后端 `config::sanitize` 同一口径。
 *
 * 为什么要两边都做：前端是为了「输入框里立刻看到纠正后的值」，后端是为了
 * 「无论谁调 save_config 都存不进非法值」。只做一边都会出现「界面显示 A、
 * 实际存的是 B」这种最难排查的不一致。
 */
export function normalizeConfig(input: AppConfig): AppConfig {
  const tasks = input.tasks.map((t) => {
    const days = Array.from(
      new Set((t.schedule.weekdays ?? []).filter((d) => d >= 0 && d <= 6))
    ).sort((x, y) => x - y);
    const schedule = {
      ...t.schedule,
      jitter_mins: clamp(t.schedule.jitter_mins, 0, JITTER_LIMIT, 0),
      // 一天都不选等于永不执行，退回每天——与后端 sanitize 口径一致
      weekdays: days.length > 0 ? days : ALL_WEEKDAYS,
    };
    // 签到任务没有步数字段，只规范时间表
    if (t.kind !== "zepp-step") return { ...t, schedule };
    const step = normalizeStepSettings(t as unknown as Partial<StepSettings> & Record<string, unknown>);
    return withStep({ ...t, schedule, account_id: t.account_id ?? "" }, step);
  });
  return {
    ...input,
    tasks,
    sleep_gap_secs: clamp(input.sleep_gap_secs, 0, GAP_LIMIT, 15),
  };
}
