/**
 * 刷步目标策略与预测：与后端 `cloud/src/zepp_策略.rs` 同一套公式。
 *
 * 纯函数、无 IO、无随机：输入草稿设置 + 时间表 + 「现在」，输出每次计划点预计写入的步数区间
 * 以及今日终值。所有边界与后端 `sanitize` / `step_bounds` / `decide` 保持一致，
 * 任何一处改公式必须同时改三处（TS / 桌面 Rust / 云端 Rust）并过 `zeppPlan.test.ts` 的向量表。
 */

export type StepMode = "range" | "fixed" | "segments" | "incremental";

export interface StepSegment {
  from: string;
  to: string;
  min_step: number;
  max_step: number;
}

/** 刷步任务的全部步数设置，缺省即旧行为（区间随机、60% 下限、22:00 满额、只增不减、追加 150–800）。 */
export interface StepSettings {
  min_step: number;
  max_step: number;
  verify: boolean;
  auto_bind: boolean;
  step_mode: StepMode;
  fixed_step: number;
  segments: StepSegment[];
  ramp_floor_pct: number;
  ramp_end: string;
  daily_cap: number;
  inc_min: number;
  inc_max: number;
  keep_higher: boolean;
  readback_retries: number;
  readback_interval_secs: number;
  repost_on_mismatch: boolean;
  device_id: string;
  min_gap_mins: number;
  daily_swing_pct: number;
  daily_goal: number;
  stagger_mins: number;
}

export const MAX_STEP_LIMIT = 100_000;
export const MAX_JITTER_MINS = 120;
export const MAX_INC_STEP = 5_000;
export const MAX_SEGMENTS = 12;

export function defaultStepSettings(): StepSettings {
  return {
    min_step: 18_000,
    max_step: 25_000,
    verify: true,
    auto_bind: true,
    step_mode: "range",
    fixed_step: 20_000,
    segments: [],
    ramp_floor_pct: 60,
    ramp_end: "22:00",
    daily_cap: 0,
    inc_min: 150,
    inc_max: 800,
    keep_higher: true,
    readback_retries: 3,
    readback_interval_secs: 1,
    repost_on_mismatch: false,
    device_id: "",
    min_gap_mins: 0,
    daily_swing_pct: 0,
    daily_goal: 0,
    stagger_mins: 0,
  };
}

export const STEP_MODES: StepMode[] = ["range", "fixed", "segments", "incremental"];

export function stepModeLabel(mode: StepMode): string {
  switch (mode) {
    case "fixed":
      return "固定步数";
    case "segments":
      return "分时段";
    case "incremental":
      return "每日递增";
    default:
      return "区间随机";
  }
}

export function stepModeHint(mode: StepMode): string {
  switch (mode) {
    case "fixed":
      return "每次都写同一个数，最确定";
    case "segments":
      return "不同时段写不同区间，比如早晚多、白天少";
    case "incremental":
      return "只比当天已有的多一点点，最像真的走路";
    default:
      return "在最小–最大之间随机，按时刻折算";
  }
}

/** 从任务/草稿的平铺字段里取出完整设置；没有的字段按默认，不做裁剪（输入中的值原样保留）。 */
export function stepSettingsOf(input: Partial<StepSettings> & Record<string, unknown>): StepSettings {
  const d = defaultStepSettings();
  const num = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) ? v : fallback);
  const bool = (v: unknown, fallback: boolean) => (typeof v === "boolean" ? v : fallback);
  const str = (v: unknown, fallback: string) => (typeof v === "string" ? v : fallback);
  const mode = STEP_MODES.includes(input.step_mode as StepMode)
    ? (input.step_mode as StepMode)
    : d.step_mode;
  return {
    min_step: num(input.min_step, d.min_step),
    max_step: num(input.max_step, d.max_step),
    verify: bool(input.verify, d.verify),
    auto_bind: bool(input.auto_bind, d.auto_bind),
    step_mode: mode,
    fixed_step: num(input.fixed_step, d.fixed_step),
    segments: Array.isArray(input.segments) ? input.segments : d.segments,
    ramp_floor_pct: num(input.ramp_floor_pct, d.ramp_floor_pct),
    ramp_end: str(input.ramp_end, d.ramp_end),
    daily_cap: num(input.daily_cap, d.daily_cap),
    inc_min: num(input.inc_min, d.inc_min),
    inc_max: num(input.inc_max, d.inc_max),
    keep_higher: bool(input.keep_higher, d.keep_higher),
    readback_retries: num(input.readback_retries, d.readback_retries),
    readback_interval_secs: num(input.readback_interval_secs, d.readback_interval_secs),
    repost_on_mismatch: bool(input.repost_on_mismatch, d.repost_on_mismatch),
    device_id: str(input.device_id, d.device_id),
    min_gap_mins: num(input.min_gap_mins, d.min_gap_mins),
    daily_swing_pct: num(input.daily_swing_pct, d.daily_swing_pct),
    daily_goal: num(input.daily_goal, d.daily_goal),
    stagger_mins: num(input.stagger_mins, d.stagger_mins),
  };
}

/** 解析 `HH:MM`（允许 `24:00` = 1440）。非法返回 null。 */
export function parseHhmm24(s: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(s.trim());
  if (!m) return null;
  const h = Number(m[1]);
  const min = Number(m[2]);
  if (h === 24 && min === 0) return 1440;
  if (h < 24 && min < 60) return h * 60 + min;
  return null;
}

export function formatHhmm(minutes: number): string {
  const h = Math.min(23, Math.floor(minutes / 60));
  return String(h).padStart(2, "0") + ":" + String(minutes % 60).padStart(2, "0");
}

/** 折算截止时刻（分钟）：只在 06:00–23:59 有效。 */
export function rampEndMinutes(raw: string): number | null {
  const m = parseHhmm24(raw);
  return m !== null && m >= 360 && m <= 1439 ? m : null;
}

/** 区间模式在当天 `minutes` 时刻的折算区间（不含每日浮动与上限）。 */
export function stepBounds(s: StepSettings, minutes: number): { lo: number; hi: number } {
  const a = s.min_step <= s.max_step ? s.min_step : s.max_step;
  const b = s.min_step <= s.max_step ? s.max_step : s.min_step;
  const end = rampEndMinutes(s.ramp_end) ?? 22 * 60;
  const floor = Math.max(30, Math.min(100, s.ramp_floor_pct)) / 100;
  const rate = Math.max(floor, Math.min(1, minutes / end));
  const lo = Math.floor(rate * a);
  const hi = Math.floor(rate * b);
  return lo > hi ? { lo: hi, hi: lo } : { lo, hi };
}

/** 分时段模式下 `minutes` 所在段的目标区间。 */
export function segmentBounds(s: StepSettings, minutes: number): { lo: number; hi: number } | null {
  for (const seg of s.segments) {
    const from = parseHhmm24(seg.from);
    const to = parseHhmm24(seg.to);
    if (from === null || to === null) continue;
    if (minutes >= from && minutes < to) {
      const lo = Math.min(seg.min_step, seg.max_step);
      const hi = Math.max(seg.min_step, seg.max_step);
      return { lo, hi };
    }
  }
  return null;
}

/** 当天系数：`1 ± pct%`，种子 md5(任务id:业务日)，与后端 `swing_factor` 同实现。 */
export function swingFactor(pct: number, taskId: string, businessDay: string): number {
  if (pct === 0) return 1;
  const digest = md5Bytes(taskId + ":" + businessDay);
  const raw =
    ((digest[0] << 24) >>> 0) + (digest[1] << 16) + (digest[2] << 8) + digest[3];
  const frac = raw / 4_294_967_296;
  const p = Math.min(15, pct);
  return 1 + (frac * 2 - 1) * (p / 100);
}

// ---------- 最小 md5（UTF-8 字节，仅用于每日浮动的稳定种子） ----------

function md5Bytes(input: string): number[] {
  const bytes = new TextEncoder().encode(input);
  const msg: number[] = Array.from(bytes);
  const bitLen = bytes.length * 8;
  msg.push(0x80);
  while (msg.length % 64 !== 56) msg.push(0);
  for (let i = 0; i < 8; i++) msg.push(i < 4 ? (bitLen >>> (8 * i)) & 0xff : 0);
  const shifts = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
  ];
  const K: number[] = [];
  for (let i = 0; i < 64; i++) K.push(Math.floor(Math.abs(Math.sin(i + 1)) * 4294967296));
  let a0 = 0x67452301;
  let b0 = 0xefcdab89;
  let c0 = 0x98badcfe;
  let d0 = 0x10325476;
  const rol = (v: number, c: number) => ((v << c) | (v >>> (32 - c))) >>> 0;
  for (let off = 0; off < msg.length; off += 64) {
    const M: number[] = [];
    for (let j = 0; j < 16; j++) {
      const i = off + j * 4;
      M.push((msg[i] | (msg[i + 1] << 8) | (msg[i + 2] << 16) | (msg[i + 3] << 24)) >>> 0);
    }
    let A = a0;
    let B = b0;
    let C = c0;
    let D = d0;
    for (let i = 0; i < 64; i++) {
      let F = 0;
      let g = 0;
      if (i < 16) {
        F = (B & C) | (~B & D);
        g = i;
      } else if (i < 32) {
        F = (D & B) | (~D & C);
        g = (5 * i + 1) % 16;
      } else if (i < 48) {
        F = B ^ C ^ D;
        g = (3 * i + 5) % 16;
      } else {
        F = C ^ (B | ~D);
        g = (7 * i) % 16;
      }
      const tmp = D;
      D = C;
      C = B;
      B = (B + rol((A + F + K[i] + M[g]) >>> 0, shifts[i])) >>> 0;
      A = tmp;
    }
    a0 = (a0 + A) >>> 0;
    b0 = (b0 + B) >>> 0;
    c0 = (c0 + C) >>> 0;
    d0 = (d0 + D) >>> 0;
  }
  const out: number[] = [];
  for (const v of [a0, b0, c0, d0]) for (let i = 0; i < 4; i++) out.push((v >>> (8 * i)) & 0xff);
  return out;
}

/** 今日剩余计划次数（含本次）：当前分钟之后还有几个固定时点，再 + 1。 */
export function remainingSlots(times: string[], minutes: number): number {
  const ahead = times
    .map((t) => parseHhmm24(t))
    .filter((m): m is number => m !== null && m > minutes && m < 1440).length;
  return ahead + 1;
}

// ---------- 决策（与后端 decide 同语义，返回区间或单值） ----------

export type PlanDecision =
  | { kind: "target"; lo: number; hi: number; exact: boolean; note?: string }
  | { kind: "skip"; reason: string };

export interface DecisionInput {
  settings: StepSettings;
  minutes: number;
  current: number | null;
  planned_remaining: number;
  swing: number;
}

function clampCap(lo: number, hi: number, cap: number): { lo: number; hi: number } {
  let a = lo;
  let b = hi;
  if (a > b) [a, b] = [b, a];
  if (cap > 0) b = Math.min(b, cap);
  return { lo: Math.min(a, b), hi: b };
}

/** 算本次目标的区间。实际执行时区间内随机取一个（`daily_goal` 除外：固定值）。 */
export function decidePlan(input: DecisionInput): PlanDecision {
  const s = input.settings;
  const cap = s.daily_cap;
  if (cap > 0 && input.current !== null && input.current >= cap) {
    return { kind: "skip", reason: `已达单日上限 ${cap} 步` };
  }
  const scaled = (lo: number, hi: number) => {
    let a = Math.floor(lo * input.swing);
    let b = Math.floor(hi * input.swing);
    if (a > b) [a, b] = [b, a];
    if (cap > 0) b = Math.min(b, cap);
    return { lo: Math.min(a, b), hi: b };
  };
  if (s.step_mode === "incremental") {
    const cur = input.current;
    if (cur === null) {
      // 不知道当日现值：预算类只能给范围，无法给确切值
      if (s.daily_goal > 0) {
        const remaining = Math.max(1, input.planned_remaining);
        const share = Math.ceil(s.daily_goal / remaining);
        const lo = Math.min(share, s.daily_cap > 0 ? s.daily_cap : share);
        return {
          kind: "target",
          lo: 1,
          hi: Math.max(1, lo),
          exact: false,
          note: `按 ${remaining} 次等分每次约 ${share}，以执行时现值为准`,
        };
      }
      return { kind: "target", lo: 1, hi: Math.max(1, s.inc_max), exact: false };
    }
    if (s.daily_goal > 0) {
      if (cur >= s.daily_goal) return { kind: "skip", reason: "今日目标已达成" };
      const gap = s.daily_goal - cur;
      const remaining = Math.max(1, input.planned_remaining);
      const delta = Math.max(1, Math.ceil(gap / remaining));
      let target = Math.min(cur + delta, s.daily_goal);
      if (cap > 0) target = Math.min(target, cap);
      if (target > cur) return { kind: "target", lo: target, hi: target, exact: true };
      return { kind: "skip", reason: "已达单日上限" };
    }
    let lo = cur + s.inc_min;
    let hi = cur + Math.max(s.inc_max, s.inc_min);
    if (cap > 0) {
      lo = Math.min(lo, cap);
      hi = Math.min(hi, cap);
    }
    if (hi <= cur) return { kind: "skip", reason: "无需追加" };
    return { kind: "target", lo: Math.max(cur + 1, lo), hi, exact: lo === hi };
  }

  let range: { lo: number; hi: number };
  let exact = false;
  switch (s.step_mode) {
    case "fixed": {
      const v = Math.max(1, Math.min(MAX_STEP_LIMIT, s.fixed_step));
      const capped = cap > 0 ? Math.min(v, Math.max(1, cap)) : v;
      range = { lo: capped, hi: capped };
      exact = true;
      break;
    }
    case "segments": {
      const seg = segmentBounds(s, input.minutes);
      const base = seg ?? stepBounds(s, input.minutes);
      range = scaled(base.lo, base.hi);
      range = { lo: Math.max(1, range.lo), hi: Math.max(1, range.hi) };
      break;
    }
    default: {
      const base = stepBounds(s, input.minutes);
      range = scaled(base.lo, base.hi);
      range = { lo: Math.max(1, range.lo), hi: Math.max(1, range.hi) };
    }
  }
  if (cap > 0) range.hi = Math.min(range.hi, cap);
  if (range.lo > range.hi) range.lo = range.hi;
  // 只增不减：现值已经不低于本次目标时，会在现值上追加 inc 区间（实际落点未知，给范围）
  if (s.verify && s.keep_higher && input.current !== null && input.current >= range.hi) {
    const cur = input.current;
    let lo = cur + s.inc_min;
    let hi = cur + Math.max(s.inc_max, s.inc_min);
    if (cap > 0) {
      lo = Math.min(lo, cap);
      hi = Math.min(hi, cap);
    }
    if (hi <= cur) return { kind: "skip", reason: "目标不高于当日现值" };
    return {
      kind: "target",
      lo: Math.max(cur + 1, lo),
      hi,
      exact: false,
      note: `若执行时当日已有更高步数，改为在其上追加 ${s.inc_min}–${Math.max(s.inc_max, s.inc_min)} 步`,
    };
  }
  if (range.hi === 0) return { kind: "skip", reason: "目标为 0 步，不写入" };
  if (exact || range.lo === range.hi) exact = true;
  return { kind: "target", lo: range.lo, hi: range.hi, exact };
}

// ---------- 今日时间线预测 ----------

export interface PlannedSlot {
  /** 当天分钟数，或顺延到明天的第一点 */
  minutes: number;
  time: string;
  /** 是否属于明天（今天已无剩余计划点）*/
  tomorrow: boolean;
  /** 本次写入的绝对目标区间 */
  lo: number;
  hi: number;
  exact: boolean;
  /** 每日递增（未设今日目标）：本次只多走的区间（+addLo–addHi 步） */
  addLo?: number;
  addHi?: number;
  /** 每日递增 + 今日目标：进度 from → to */
  from?: number;
  to?: number;
  note?: string;
  /** 是否会被跳过及原因（如 min_gap / 已达上限） */
  skip?: string;
}

export interface TodayPlan {
  /** 今天剩余计划点（最多列 8 个） */
  slots: PlannedSlot[];
  /** 未列出的剩余次数 */
  hidden: number;
  /** 今日终值上界（含上限），今天没有剩余点时为 null */
  finalHi: number | null;
  finalExact: boolean;
  /** 段提示 / 折算说明等 */
  notes: string[];
  /** 今日是否已无可执行点，只显示明日第一点 */
  nextIsTomorrow: boolean;
  /** 今日计划次数（不含必跳过的，用于配额提示） */
  plannedCount: number;
}

export interface PlanContext {
  settings: StepSettings;
  schedule: { times: string[]; weekdays: number[]; jitter_mins: number };
  now: Date;
  /** 任务 id（每日浮动种子用）；缺省用 now 的本地日期作业务日 */
  taskId?: string;
  /** 今日已知的当前步数（上次成功写入值），未知传 null */
  current?: number | null;
}

/** 本地日期字符串 YYYY-MM-DD */
export function localDay(now: Date): string {
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  return `${now.getFullYear()}-${m}-${d}`;
}

function slotsOnDay(day: Date, times: string[]): number[] {
  const out: number[] = [];
  for (const t of times) {
    const m = parseHhmm24(t);
    if (m === null || m >= 1440) continue;
    const h = Math.floor(m / 60);
    const min = m % 60;
    const slot = new Date(day);
    slot.setHours(h, min, 0, 0);
    // 夏令时跳过不存在的分钟
    if (slot.getHours() === h && slot.getMinutes() === min) out.push(m);
  }
  return out.sort((a, b) => a - b).slice(0, 60);
}

/**
 * 计算今天的剩余计划时间线与预计步数。
 *
 * 规则（与 `docs/刷步任务自定义扩展方案.md` §8.1 一致）：
 * - 计划点按时间表与星期；今天已无剩余时顺延到明天的第一个点；
 * - `range` 上界按「计划点 + 随机延迟上限」的折算比例算，下界按计划点本身；
 * - `fixed` 单值；`segments` 取计划点到延迟上限覆盖的段并集；
 * - `incremental` 按现值逐点推算：带 `daily_goal` 时给确切数字与进度，
 *   不带时显示每次追加区间（+addLo–addHi 步）；现值未知时按 0 估算并注明。
 */
export function planToday(ctx: PlanContext): TodayPlan {
  const { settings: s, schedule, now } = ctx;
  const day = localDay(now);
  const notes: string[] = [];
  const minuteNow = now.getHours() * 60 + now.getMinutes();
  const jitter = Math.max(0, Math.min(MAX_JITTER_MINS, schedule.jitter_mins));
  const incremental = s.step_mode === "incremental";

  const allowedToday = schedule.weekdays.includes(now.getDay());
  const todayTimes = allowedToday ? slotsOnDay(now, schedule.times) : [];
  const ahead = todayTimes.filter((m) => m > minuteNow);

  const empty = (): TodayPlan => ({
    slots: [],
    hidden: 0,
    finalHi: null,
    finalExact: false,
    notes,
    nextIsTomorrow: true,
    plannedCount: 0,
  });

  if (!ahead.length) {
    // 顺延到明天（或下一个允许的星期）的第一个点
    for (let off = 1; off <= 7; off++) {
      const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + off);
      if (!schedule.weekdays.includes(d.getDay())) continue;
      const first = slotsOnDay(d, schedule.times)[0];
      if (first === undefined) break;
      const slot = slotPlan(s, first, jitter, null, 1, 1);
      return {
        slots: [{ ...slot, minutes: first, time: formatHhmm(first), tomorrow: true }],
        hidden: 0,
        finalHi: slot.skip ? null : slot.hi,
        finalExact: slot.exact,
        notes,
        nextIsTomorrow: true,
        plannedCount: slot.skip ? 0 : 1,
      };
    }
    return empty();
  }

  const swing = s.daily_goal > 0 || s.step_mode !== "range"
    ? 1
    : swingFactor(s.daily_swing_pct, ctx.taskId ?? "", day);
  if (swing !== 1) notes.push(`含每日浮动 ±${s.daily_swing_pct}%`);

  let current: number | null = ctx.current ?? (incremental ? 0 : null);
  if (incremental && ctx.current == null) {
    notes.push("按今日已有 0 步估算；执行时以当时实际已有步数重新等分");
  }
  const slots: PlannedSlot[] = [];
  let prevAt: number | null = null;
  let plannedCount = 0;
  for (let i = 0; i < ahead.length; i++) {
    const m = ahead[i];
    // 含本次在内还剩几次：ahead.length - i（与后端「当前分钟之后的时点数 + 1」在时点当下同值）
    const remaining = Math.max(1, ahead.length - i);
    const before = current;
    const slot = slotPlan(s, m, jitter, before, remaining, swing);
    // 最小间隔：与上一计划点（或今天更早的执行）间隔不足 → 标注将跳过
    if (s.min_gap_mins > 0) {
      const gapFromPrev = prevAt !== null ? m - prevAt : null;
      if (gapFromPrev !== null && gapFromPrev < s.min_gap_mins) {
        slot.skip = `将跳过：距上一计划点不足 ${s.min_gap_mins} 分钟`;
      }
    }
    prevAt = m;
    if (!slot.skip && incremental && before !== null && slot.from === undefined) {
      slot.from = before;
      slot.to = slot.hi;
    }
    slots.push({ ...slot, minutes: m, time: formatHhmm(m), tomorrow: false });
    if (!slot.skip) {
      plannedCount++;
      if (incremental) current = slot.hi;
    }
  }
  // 只列前 8 个，其余折叠
  const hidden = Math.max(0, slots.length - 8);
  const shown = slots.slice(0, 8);
  const last = [...slots].reverse().find((p) => !p.skip);
  const finalHi = last ? last.hi : null;
  const finalExact = last ? last.exact : false;
  // 说明文字
  if (s.step_mode === "range") {
    const floor = Math.max(30, Math.min(100, s.ramp_floor_pct));
    const end = formatHhmm(rampEndMinutes(s.ramp_end) ?? 22 * 60);
    notes.push(
      floor >= 100
        ? "不按时刻折算：任意时刻都在完整区间随机"
        : `按时刻折算：${floor}% 起步 → ${end} 满额（可改）`,
    );
  }
  if (s.verify && s.keep_higher && s.step_mode !== "incremental") {
    notes.push(
      `若执行时当日已有更高步数，改为在其上追加 ${s.inc_min}–${Math.max(s.inc_max, s.inc_min)} 步`,
    );
  }
  if (s.daily_goal > 0 && incremental) {
    notes.push("设了今日目标后，每日浮动不生效");
  }
  return {
    slots: shown,
    hidden,
    finalHi,
    finalExact,
    notes,
    nextIsTomorrow: false,
    plannedCount,
  };
}

interface SlotCalc {
  lo: number;
  hi: number;
  exact: boolean;
  addLo?: number;
  addHi?: number;
  from?: number;
  to?: number;
  note?: string;
  skip?: string;
}

function slotPlan(
  s: StepSettings,
  minutes: number,
  jitter: number,
  current: number | null,
  remaining: number,
  swing: number,
): SlotCalc {
  if (s.step_mode === "segments") {
    const from = segmentBounds(s, minutes);
    const late = Math.min(1439, minutes + jitter);
    const to = segmentBounds(s, late);
    if (from && to && (from.lo !== to.lo || from.hi !== to.hi)) {
      const lo = Math.min(from.lo, to.lo);
      const hi = Math.max(from.hi, to.hi);
      const capped = clampCap(lo, hi, s.daily_cap);
      return {
        lo: capped.lo,
        hi: capped.hi,
        exact: capped.lo === capped.hi,
        note: "延迟后可能落入下一时段，范围为两段合并",
      };
    }
    const seg = from ?? stepBounds(s, minutes);
    const lo = Math.max(1, Math.floor(seg.lo * swing));
    const hi0 = Math.max(1, Math.floor(seg.hi * swing));
    const capped = clampCap(lo, hi0, s.daily_cap);
    return { lo: capped.lo, hi: capped.hi, exact: capped.lo === capped.hi };
  }
  if (s.step_mode === "range") {
    // 预测口径：下界按计划点本身算，上界按「计划点 + 随机延迟上限」算
    const atSlot = stepBounds(s, minutes);
    const atLate = stepBounds(s, Math.min(1439, minutes + jitter));
    const lo0 = Math.max(1, Math.floor(atSlot.lo * swing));
    const hi0 = Math.max(1, Math.floor(Math.max(atSlot.hi, atLate.hi) * swing));
    if (s.verify && s.keep_higher && current !== null && current >= hi0) {
      return incrementalRange(current, s, "若执行时当日已有更高步数，改为在其上追加");
    }
    const capped = clampCap(lo0, hi0, s.daily_cap);
    return { lo: capped.lo, hi: capped.hi, exact: capped.lo === capped.hi };
  }
  const d = decidePlan({
    settings: s,
    minutes,
    current,
    planned_remaining: remaining,
    swing,
  });
  if (d.kind === "skip") return { lo: 0, hi: 0, exact: true, skip: d.reason, note: d.reason };
  if (s.step_mode === "incremental") {
    if (s.daily_goal > 0) {
      return { lo: d.lo, hi: d.hi, exact: d.exact, from: current ?? 0, to: d.hi, note: d.note };
    }
    const base = current ?? 0;
    return {
      lo: d.lo,
      hi: d.hi,
      exact: d.lo === d.hi,
      addLo: Math.max(0, d.lo - base),
      addHi: Math.max(0, d.hi - base),
      note: d.note,
    };
  }
  return { lo: d.lo, hi: d.hi, exact: d.exact, note: d.note };
}

function incrementalRange(cur: number, s: StepSettings, note: string): SlotCalc {
  let lo = cur + s.inc_min;
  let hi = cur + Math.max(s.inc_max, s.inc_min);
  if (s.daily_cap > 0) {
    lo = Math.min(lo, s.daily_cap);
    hi = Math.min(hi, s.daily_cap);
  }
  if (hi <= cur) return { lo: 0, hi: 0, exact: true, skip: "目标不高于当日现值", note: "目标不高于当日现值" };
  const base = Math.max(cur + 1, lo);
  return { lo: base, hi, exact: base === hi, addLo: Math.max(0, base - cur), addHi: Math.max(0, hi - cur), note };
}

/** 把区间格式化成「10,800–15,000 步」或「12,000 步」。 */
export function formatRange(lo: number, hi: number, exact = false): string {
  const nf = new Intl.NumberFormat("zh-CN");
  if (exact || lo === hi) return nf.format(lo) + " 步";
  return nf.format(lo) + "–" + nf.format(hi) + " 步";
}

/** 紧凑格式：约 10.8–15.9k 步，给任务卡折叠态。 */
export function formatCompactRange(lo: number, hi: number, exact = false): string {
  const k = (v: number) => {
    const x = Math.round((v / 1000) * 10) / 10;
    return (Number.isInteger(x) ? String(x) : x.toFixed(1)) + "k";
  };
  if (exact || lo === hi) return "约 " + k(lo) + " 步";
  return "约 " + k(lo) + "–" + k(hi) + " 步";
}
