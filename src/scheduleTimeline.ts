import { KIND_LABEL, type TaskConfig } from "./api";

export const MINUTES_PER_DAY = 24 * 60;

export function dailySlots(tasks: TaskConfig[], weekday: number) {
  const byTime = new Map<string, Set<string>>();
  for (const task of tasks) {
    if (!task.enabled || !task.schedule.weekdays.includes(weekday)) continue;
    for (const time of task.schedule.times) {
      if (!/^(?:[01]\d|2[0-3]):[0-5]\d$/.test(time)) continue;
      const names = byTime.get(time) ?? new Set<string>();
      names.add(task.name || KIND_LABEL[task.kind]);
      byTime.set(time, names);
    }
  }
  // The ruler shows configured slots. The scheduler is the source for actual runs and retries.
  return [...byTime]
    .sort(([first], [second]) => first.localeCompare(second))
    .map(([time, names]) => {
      const [hour, minute] = time.split(":").map(Number);
      return { time, minute: hour * 60 + minute, names: [...names] };
    });
}

export function splitNextRun(label: string) {
  // Separate the clock for display while keeping all scheduler-provided date and delay text.
  const match = /^(?:(周[日一二三四五六]) )?(\d{2}:\d{2})（([^）]+)）$/.exec(label);
  return match ? { clock: match[2], context: `${match[1] ?? "今天"} · ${match[3]}` } : null;
}
