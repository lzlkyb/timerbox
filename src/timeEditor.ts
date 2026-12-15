import type { Schedule } from "./api";

export function parseTimes(value: string): { times: string[]; error: string; duplicates?: number } {
  const parts = value.split(/[\s,，、;；]+/).filter(Boolean);
  const times = new Set<string>();
  for (const part of parts) {
    const match = /^(\d|[01]\d|2[0-3])[:：]([0-5]\d)$/.exec(part);
    if (!match) {
      return { times: [], error: `「${part}」无效，请用 24 小时制，如 08:30。` };
    }
    times.add(match[1].padStart(2, "0") + ":" + match[2]);
  }
  return { times: [...times].sort(), error: "", duplicates: parts.length - times.size };
}

// 与 scheduler::compute_next 一致，仅考虑严格晚于当前时刻的本地计划点。
function nextSlot(schedule: Schedule, after: Date) {
  for (let offset = 0; offset <= 7; offset++) {
    const date = new Date(after.getFullYear(), after.getMonth(), after.getDate() + offset);
    if (!schedule.weekdays.includes(date.getDay())) continue;
    for (const time of schedule.times) {
      const [hour, minute] = time.split(":").map(Number);
      const slot = new Date(date);
      slot.setHours(hour, minute, 0, 0);
      // 跳过夏令时切换时不存在的分钟。
      if (slot > after && slot.getHours() === hour && slot.getMinutes() === minute) return slot;
    }
  }
}

export function previewSchedule(schedule: Schedule, now: Date) {
  const slot = nextSlot(schedule, now);
  if (!slot) return null;
  const following = nextSlot(schedule, slot);
  // 随机延迟最多到下一时点的前一分钟，保存前无法预知实际随机数。
  const room = following ? (following.getTime() - slot.getTime()) / 60000 - 1 : Infinity;
  const delay = Math.min(room, schedule.jitter_mins);
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  const day = slot.toDateString() === now.toDateString() ? "今天"
    : slot.toDateString() === tomorrow.toDateString() ? "明天"
    : `${slot.getMonth() + 1} 月 ${slot.getDate()} 日 周${"日一二三四五六"[slot.getDay()]}`;
  return { day, time: slot.toTimeString().slice(0, 5), delay };
}
