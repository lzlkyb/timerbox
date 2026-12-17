import type { AppConfig } from "./api";

/** 单次执行步数上限，与后端 config::MAX_STEP_LIMIT 保持一致 */
export const STEP_LIMIT = 100_000;
/** 账号间隔上限（秒），与后端 config::MAX_GAP_SECS 一致 */
export const GAP_LIMIT = 3_600;
/** 抖动上限（分钟），与后端 config::MAX_JITTER_MINS 一致 */
export const JITTER_LIMIT = 30;

const ALL_WEEKDAYS = [0, 1, 2, 3, 4, 5, 6];

function clamp(v: number, lo: number, hi: number, fallback: number): number {
  // `Number("")` 是 0、`Number("abc")` 是 NaN，前者会静默变成合法值，
  // 所以调用方必须先判空串；这里只负责「非数字回落、超界钳制」。
  const n = Number.isFinite(v) ? Math.round(v) : fallback;
  return Math.max(lo, Math.min(hi, n));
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
    const a = clamp(t.min_step, 0, STEP_LIMIT, 18000);
    const b = clamp(t.max_step, 0, STEP_LIMIT, 25000);
    return {
      ...t,
      schedule,
      account_id: t.account_id ?? "",
      // 区间反向不是错误输入，是「用户先填大后填小」，静默交换比报错友好
      min_step: Math.min(a, b),
      max_step: Math.max(a, b),
      // 旧配置没有这个字段：默认开启（与后端 serde default 一致）
      auto_bind: t.auto_bind ?? true,
    };
  });
  return {
    ...input,
    tasks,
    sleep_gap_secs: clamp(input.sleep_gap_secs, 0, GAP_LIMIT, 15),
  };
}
