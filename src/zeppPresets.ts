/**
 * 刷步设置的内置预设、分段编辑辅助与校验。
 *
 * 纯函数、无 IO：预设写入字段而不是新增概念；校验分「错误」（禁止保存）与「提醒」（可保存但会提示后果）。
 * 规则与 `docs/刷步任务自定义扩展方案.md` §4.2 / §7 / §8 对齐，后端 `StepSettings::sanitize` 是最后一道闸。
 */
import { defaultStepSettings, MAX_INC_STEP, MAX_SEGMENTS, MAX_STEP_LIMIT, parseHhmm24, rampEndMinutes, type StepSegment, type StepSettings } from "./zeppPlan";

const STEP_LIMIT = MAX_STEP_LIMIT;
import { sanitizeSegments } from "./normalize";

export interface StepPreset {
  id: string;
  label: string;
  /** 一句说明，让小白知道这个方案是什么 */
  desc: string;
  /** 写入的设置；未列出的字段（上限、设备、间隔等）保持用户当前值 */
  patch: Partial<StepSettings>;
}

/** 分时段示例（§4.2）：上午 3–5k、中午 8–12k、晚上 15–20k。 */
export const DEFAULT_SEGMENTS: StepSegment[] = [
  { from: "00:00", to: "09:00", min_step: 2000, max_step: 4000 },
  { from: "09:00", to: "18:00", min_step: 8000, max_step: 12000 },
  { from: "18:00", to: "24:00", min_step: 15000, max_step: 20000 },
];

export const STEP_PRESETS: StepPreset[] = [
  {
    id: "commute",
    label: "日常通勤",
    desc: "区间随机 8,000–12,000 步，按时刻折算",
    patch: {
      step_mode: "range",
      min_step: 8000,
      max_step: 12000,
      ramp_floor_pct: 60,
      ramp_end: "22:00",
      keep_higher: true,
      inc_min: 150,
      inc_max: 800,
      daily_goal: 0,
      verify: true,
    },
  },
  {
    id: "steady",
    label: "稳定两万",
    desc: "每天固定写 20,000 步",
    patch: { step_mode: "fixed", fixed_step: 20000, verify: true, daily_goal: 0 },
  },
  {
    id: "segments",
    label: "分时段",
    desc: "上午 2–4k、白天 8–12k、晚上 15–20k",
    patch: {
      step_mode: "segments",
      segments: DEFAULT_SEGMENTS.map((s) => ({ ...s })),
      verify: true,
      daily_goal: 0,
    },
  },
  {
    id: "weekend",
    label: "周末佛系",
    desc: "区间随机 5,000–8,000 步",
    patch: {
      step_mode: "range",
      min_step: 5000,
      max_step: 8000,
      ramp_floor_pct: 60,
      ramp_end: "22:00",
      keep_higher: true,
      inc_min: 150,
      inc_max: 800,
      daily_goal: 0,
      verify: true,
    },
  },
  {
    id: "append",
    label: "仅追加",
    desc: "每次只在当天已有步数上多走 150–800 步",
    patch: { step_mode: "incremental", inc_min: 150, inc_max: 800, daily_goal: 0, verify: true },
  },
];

/** 用分段表判当前设置是否就是某个预设（只比预设声明过的字段）。 */
export function matchPreset(s: StepSettings): string | null {
  for (const p of STEP_PRESETS) {
    const match = Object.entries(p.patch).every(([k, v]) =>
      k === "segments"
        ? JSON.stringify(s.segments) === JSON.stringify(v)
        : s[k as keyof StepSettings] === v,
    );
    if (match) return p.id;
  }
  return null;
}

/** 分段表可用性：合法覆盖全天且不超段数上限。 */
export function segmentsValid(raw: unknown): boolean {
  return sanitizeSegments(raw).length > 0;
}

/** 进入分时段模式时的初始分段：已有的合法分段保留，否则用示例分段。 */
export function ensureSegments(raw: StepSegment[]): StepSegment[] {
  return segmentsValid(raw) ? raw.map((s) => ({ ...s })) : DEFAULT_SEGMENTS.map((s) => ({ ...s }));
}

/**
 * 修改第 `i` 段的结束时刻：后续一段的开始时刻跟着改；最后一段固定 `24:00`。
 * 非法或越过下一段时返回 null（界面保留用户输入并提示）。
 */
export function setSegmentEnd(segments: StepSegment[], i: number, end: string): StepSegment[] | null {
  if (i < 0 || i >= segments.length) return null;
  if (i === segments.length - 1) return null; // 最后一段必须结束于 24:00
  const to = parseHhmm24(end);
  const from = parseHhmm24(segments[i].from);
  const nextTo = parseHhmm24(segments[i + 1].to);
  if (to === null || from === null || nextTo === null) return null;
  if (to <= from || to >= nextTo) return null;
  const next = segments.map((s) => ({ ...s }));
  next[i].to = to === 1440 ? "24:00" : format(to);
  next[i + 1].from = next[i].to;
  return next;
}

function format(minutes: number): string {
  return String(Math.floor(minutes / 60)).padStart(2, "0") + ":" + String(minutes % 60).padStart(2, "0");
}

/** 在最长的一段中间切一刀，新增一段（最多 12 段）。 */
export function addSegment(segments: StepSegment[]): StepSegment[] {
  const base = ensureSegments(segments);
  if (base.length >= MAX_SEGMENTS) return base;
  let target = 0;
  let span = -1;
  for (let i = 0; i < base.length; i++) {
    const a = parseHhmm24(base[i].from) ?? 0;
    const b = parseHhmm24(base[i].to) ?? 1440;
    if (b - a > span) {
      span = b - a;
      target = i;
    }
  }
  const from = parseHhmm24(base[target].from) ?? 0;
  const to = parseHhmm24(base[target].to) ?? 1440;
  const mid = Math.min(to - 1, Math.max(from + 1, from + Math.round((to - from) / 2 / 30) * 30));
  const seg = base[target];
  const left: StepSegment = { ...seg, to: format(mid) };
  const right: StepSegment = { from: format(mid), to: seg.to, min_step: seg.min_step, max_step: seg.max_step };
  return [...base.slice(0, target), left, right, ...base.slice(target + 1)];
}

/** 合并掉第 `i` 段：并入前一段（第 0 段则并入后一段），至少保留一段。 */
export function removeSegment(segments: StepSegment[], i: number): StepSegment[] {
  const base = segments.map((s) => ({ ...s }));
  if (base.length <= 1 || i < 0 || i >= base.length) return base;
  if (i === 0) {
    base[1].from = "00:00";
    return base.slice(1);
  }
  base[i - 1].to = base[i].to;
  return [...base.slice(0, i), ...base.slice(i + 1)];
}

/** 修改某段的步数区间（反向自动交换，夹到合法范围）。 */
export function setSegmentSteps(
  segments: StepSegment[],
  i: number,
  patch: Partial<Pick<StepSegment, "min_step" | "max_step">>,
): StepSegment[] {
  return segments.map((s, index) => {
    if (index !== i) return s;
    const next = { ...s, ...patch };
    let a = Math.max(0, Math.min(STEP_LIMIT, Math.round(Number.isFinite(next.min_step) ? next.min_step : 0)));
    let b = Math.max(0, Math.min(STEP_LIMIT, Math.round(Number.isFinite(next.max_step) ? next.max_step : 0)));
    if (a > b) [a, b] = [b, a];
    return { ...next, min_step: a, max_step: b };
  });
}

/** 禁止保存的错误。返回空数组才允许保存。 */
export function stepErrors(s: StepSettings): string[] {
  const out: string[] = [];
  const d = defaultStepSettings();
  if (
    !Number.isFinite(s.min_step) || !Number.isFinite(s.max_step) ||
    s.min_step < 0 || s.max_step > STEP_LIMIT || s.min_step > s.max_step
  ) {
    out.push("步数范围需在 0–100000 之间，最小值不能大于最大值");
  }
  if (s.step_mode === "fixed" && (!Number.isFinite(s.fixed_step) || s.fixed_step < 1 || s.fixed_step > STEP_LIMIT)) {
    out.push("固定步数需在 1–100000 之间");
  }
  if (s.step_mode === "segments" && !segmentsValid(s.segments)) {
    out.push("分时段必须从 00:00 起连续覆盖到 24:00（最多 12 段），请检查每一段的起止时间");
  }
  if (s.step_mode === "incremental" || s.step_mode === "range") {
    if (
      !Number.isFinite(s.inc_min) || !Number.isFinite(s.inc_max) ||
      s.inc_min < 0 || s.inc_max > MAX_INC_STEP || s.inc_min > s.inc_max
    ) {
      out.push("每次追加区间需在 0–5000 步之间，最小值不能大于最大值");
    }
  }
  if (s.step_mode === "range") {
    const floor = Number.isFinite(s.ramp_floor_pct) ? Math.round(s.ramp_floor_pct) : d.ramp_floor_pct;
    if (floor < 30 || floor > 100) out.push("折算下限需在 30%–100% 之间");
    if (rampEndMinutes(s.ramp_end) === null) out.push("折算截止时间需在 06:00–23:59 之间");
  }
  if (
    !Number.isFinite(s.readback_retries) || s.readback_retries < 1 || s.readback_retries > 5
  ) {
    out.push("回读重试次数需在 1–5 之间");
  }
  if (
    !Number.isFinite(s.readback_interval_secs) || s.readback_interval_secs < 1 || s.readback_interval_secs > 10
  ) {
    out.push("回读重试间隔需在 1–10 秒之间");
  }
  if (!Number.isFinite(s.min_gap_mins) || s.min_gap_mins < 0 || s.min_gap_mins > 720) {
    out.push("最小间隔需在 0–720 分钟之间");
  }
  if (!Number.isFinite(s.daily_swing_pct) || s.daily_swing_pct < 0 || s.daily_swing_pct > 15) {
    out.push("每日浮动需在 0–15% 之间");
  }
  if (!Number.isFinite(s.daily_cap) || s.daily_cap < 0 || s.daily_cap > STEP_LIMIT) {
    out.push("单日上限需在 0–100000 之间");
  }
  if (!Number.isFinite(s.daily_goal) || s.daily_goal < 0 || s.daily_goal > STEP_LIMIT) {
    out.push("今日目标需在 0–100000 之间");
  }
  return out;
}

/** 可以保存但需要让用户知道后果的提醒。 */
export function stepWarnings(s: StepSettings): string[] {
  const out: string[] = [];
  if (s.step_mode === "incremental" && !s.verify) {
    out.push("每日递增需要回读当日步数，保存时会强制开启回读校验");
  }
  if (s.step_mode !== "incremental" && s.verify && !s.keep_higher) {
    out.push("已关闭只增不减：当天已有更高步数时会被改写成更低的值，微信运动可能显示步数回落");
  }
  if (s.step_mode !== "incremental" && !s.verify) {
    out.push("关闭回读校验后无法得知当天已有步数，「只增不减」不生效，写入后也不会核对结果");
  }
  if (s.daily_cap > 0) {
    const target =
      s.step_mode === "fixed" ? s.fixed_step
        : s.step_mode === "incremental" && s.daily_goal > 0 ? s.daily_goal
          : s.step_mode === "segments" && s.segments.length > 0 ? Math.max(...s.segments.map((x) => x.max_step))
            : s.max_step;
    if (s.daily_cap < target) {
      out.push(`单日上限 ${fmt(s.daily_cap)} 步低于目标 ${fmt(target)} 步，超出部分会被截断到 ${fmt(s.daily_cap)} 步`);
    }
  }
  return out;
}

const fmt = (n: number) => new Intl.NumberFormat("zh-CN").format(n);

/** 把 `HH:MM` 往后挪 `minutes` 分钟；超过当天返回 null（与后端 `shift_times` 一致：越界丢弃）。 */
export function shiftHhmm(hhmm: string, minutes: number): string | null {
  const m = parseHhmm24(hhmm);
  if (m === null || m >= 1440) return null;
  const shifted = m + minutes;
  if (shifted >= 1440) return null;
  return format(shifted);
}

/**
 * 批量创建时第 `index` 个账号（从 0 数）错峰后的时间表：整体顺延 `index × stagger` 分钟，
 * 越界的时点丢弃、排序去重；一个不剩就保持原时间表（与后端 `add_zepp_tasks` 同规则）。
 */
export function staggerTimes(times: string[], index: number, stagger: number): string[] {
  if (index === 0 || stagger <= 0) return times;
  const out = Array.from(new Set(
    times.map((t) => shiftHhmm(t, index * stagger)).filter((x): x is string => x !== null),
  )).sort();
  return out.length ? out : times;
}
