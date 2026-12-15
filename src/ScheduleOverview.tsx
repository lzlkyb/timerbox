import { useState } from "react";
import { ChevronRight } from "lucide-react";
import type { AppConfig, LastRun, Status, TaskConfig } from "./api";
import { runSummary } from "./执行明细";
import { MINUTES_PER_DAY, splitNextRun } from "./scheduleTimeline";
import { displayTime, taskKey, type CloudSnapshot, type CloudTask } from "./planState";
import PlanDrawer from "./TaskCard/PlanDrawer";
import { useNow } from "./useNow";

interface Props {
  status: Status | null;
  last: LastRun | null;
  tasks: TaskConfig[];
  handoffs?: AppConfig["handoffs"];
  remote: CloudTask[];
  device: number | null;
  cloudData: Map<string, CloudSnapshot>;
}

const position = (minute: number) => (minute / MINUTES_PER_DAY) * 100 + "%";

export default function ScheduleOverview({ status, last, tasks, remote, device, cloudData, handoffs }: Props) {
  const [open, setOpen] = useState(false);
  const now = useNow();
  const localStatus = new Map(status?.tasks.map(t => [t.task_id, t]));
  const rows = tasks.map(t => {
    const local = localStatus.get(t.id);
    const cloud = t.cloud ? cloudData.get(taskKey(device, t.id))?.task : null;
    const pending = handoffs?.[t.id]?.pending;
    return { name: t.name, enabled: t.enabled, schedule: t.schedule, zone: cloud?.timezone,
      reason: pending ? "交接中" : !t.enabled ? "已暂停" : t.cloud && !cloud?.next_run_at ? "待同步" : "",
      source: t.cloud ? "云端" : "本地", label: t.cloud ? undefined : local?.next_run,
      ts: pending ? null : t.cloud ? cloud?.next_run_at : local?.next_run_at };
  }).concat(remote.map(t => ({ name: t.name, enabled: t.enabled,
    reason: !t.enabled ? "已暂停" : !t.next_run_at ? "待同步" : "",
    schedule: { times: t.schedule?.times ?? [], weekdays: t.schedule?.weekdays ?? [], jitter_mins: t.schedule?.jitter_mins ?? 0 },
    source: "云端 · " + (t.device_name || "其他设备"), zone: t.timezone, ts: t.next_run_at, label: undefined })));
  const upcoming = rows.filter(t => t.enabled && t.ts && t.ts * 1000 > now.getTime()).sort((a, b) => a.ts! - b.ts!)[0];
  const localLabel = upcoming ? upcoming.label : status?.next_run;
  const parsed = splitNextRun(localLabel || "");
  const clock = parsed?.clock || displayTime(upcoming?.ts, now).slice(-5);
  const title = upcoming || rows.find(t => t.enabled && t.label && t.label === localLabel);
  const context = parsed?.context || displayTime(upcoming?.ts, now).slice(0, -5) || "今天";
  const current = position(now.getHours() * 60 + now.getMinutes());
  const localZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const separate = rows.filter(t => t.source !== "本地" && t.zone !== localZone);
  // 异地时间不能直接标在本地时间轴上，保留原计划并明确标注时区。
  const slots = rows.filter(t => !separate.includes(t)).flatMap(t => {
    const weekday = now.getDay();
    if (t.schedule.weekdays.length && !t.schedule.weekdays.includes(weekday)) return [];
    return t.schedule.times.map(time => ({ ...t, time, minute: Number(time.slice(0, 2)) * 60 + Number(time.slice(3)) }));
  }).sort((a, b) => a.minute - b.minute);
  return <section className="schedule-board" aria-label="调度概览">
    <div className="next-execution"><span>下次执行</span><strong>{clock || "—"}</strong></div>
    <div className="next-info">
      <b>{title?.name || localLabel || "正在读取计划…"}</b>
      <span>{title ? [title.source, clock ? context : localLabel].filter(Boolean).join(" · ") : "按计划自动运行"}</span>
    </div>
    <div className="day-plot" aria-hidden="true">
      {[...new Set(slots.filter(t => !t.reason).map(t => t.minute))].map(m => <i className="day-slot" key={m} style={{ left: position(m) }} />)}
      <i className="day-now" style={{ left: current }} />
      <div className="axis-labels"><span>00</span><span>06</span><span>12</span><span>18</span><span>24</span></div>
    </div>
    <button className="agenda-open" onClick={() => setOpen(true)}>今日时间表<ChevronRight size={16} /></button>
    {open && <PlanDrawer title="今日时间表" close={() => setOpen(false)}>
      <p className="hint">{now.toLocaleDateString("zh-CN")} · 按计划设定时点排列，不含随机延迟和重试。</p>
      {!slots.length && <p>今日暂无本时区计划</p>}
      {slots.map((t, i) => <div className="agenda-row" key={i}><b>{t.time}</b><div>{t.name}<div className="hint">{t.source} {t.zone} {t.reason}</div></div></div>)}
      {separate.length > 0 && <h3>其他时区及待同步计划</h3>}
      {separate.map((t, i) => <div className="agenda-row" key={i}><div>{t.name} · {t.source} {t.reason}
        <div className="hint">{t.zone || "时区待同步"} · {t.schedule.times.join(" / ") || "暂无时点"}</div></div></div>)}
      {last && <div className="drawer-result"><b>最近执行 · {last.task_name}</b><p>{last.time} · {runSummary(last)}</p></div>}
    </PlanDrawer>}
  </section>;
}
