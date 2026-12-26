import { usePageScene } from "./agent/pageCompanion";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties, ReactNode } from "react";
import { CalendarDays, ChevronRight, Clock3 } from "lucide-react";
import type { AppConfig, LastRun, Status, TaskConfig } from "./api";
import { runSummary } from "./执行明细";
import { MINUTES_PER_DAY, splitNextRun } from "./scheduleTimeline";
import { displayTime, taskKey, type CloudSnapshot, type CloudTask } from "./planState";
import PlanDrawer from "./TaskCard/PlanDrawer";
import SiteLogo from "./brand/SiteLogo";
import { siteBrand } from "./brand/sites";
import { useNow } from "./useNow";
import { animateUI } from "./motion";

import "./styles/valley.css";

interface Props {
  active?: boolean;
  sky?: string;
  replay?: ReactNode;
  onLocate: (key: string) => void;
  status: Status | null;
  last: LastRun | null;
  tasks: TaskConfig[];
  handoffs?: AppConfig["handoffs"];
  remote: CloudTask[];
  device: number | null;
  cloudData: Map<string, CloudSnapshot>;
  /** Plan timeline can use compact site logos instead of count-only markers. */
  showBrandMarkers?: boolean;
}

const position = (minute: number) => (minute / MINUTES_PER_DAY) * 100 + "%";

export default function ScheduleOverview({ active = true, sky = "auto", replay, status, last, tasks, remote, device, cloudData, handoffs, onLocate, showBrandMarkers = false }: Props) {
  const [open, setOpen] = useState(false);
  const plotRef = useRef<HTMLDivElement>(null);
  const [plotWidth, setPlotWidth] = useState(720);
  const now = useNow();
  const reviewing = !!replay;
  const hour = now.getHours();
  const period = hour < 5 || hour >= 19 ? "night" : hour < 11 ? "morning" : hour < 15 ? "noon" : "sunset";
  useEffect(() => {
    const plot = plotRef.current;
    if (!showBrandMarkers || !plot || typeof ResizeObserver === "undefined") return;
    // 折叠后宽度为 0，保留最后一次可见尺寸，避免展开首帧把所有标记堆成多排。
    const measure = () => { if (plot.clientWidth) setPlotWidth(plot.clientWidth); };
    const observer = new ResizeObserver(measure);
    measure();
    observer.observe(plot);
    return () => observer.disconnect();
  }, [showBrandMarkers, reviewing]);
  const localStatus = new Map(status?.tasks.map(t => [t.task_id, t]));
  const rows = tasks.map(t => {
    const local = localStatus.get(t.id);
    const cloud = t.cloud ? cloudData.get(taskKey(device, t.id))?.task : null;
    const pending = handoffs?.[t.id]?.pending;
    const brandId = t.kind === "zepp-step" ? t.kind : t.kind === "site-checkin" ? t.template : t.site;
    return { key: taskKey(null, t.id), name: t.name, brand: siteBrand(brandId), enabled: t.enabled, schedule: t.schedule, zone: cloud?.timezone,
      reason: pending ? "交接中" : !t.enabled ? "已暂停" : t.cloud && !cloud?.next_run_at ? "待同步" : "",
      source: t.cloud ? "云端" : "本地", label: t.cloud ? undefined : local?.next_run,
      ts: pending ? null : t.cloud ? cloud?.next_run_at : local?.next_run_at };
  }).concat(remote.map(t => ({ key: "remote:" + taskKey(t.device_id, t.local_id), name: t.name, enabled: t.enabled,
    reason: !t.enabled ? "已暂停" : !t.next_run_at ? "待同步" : "", brand: siteBrand(t.kind),
    schedule: { times: t.schedule?.times ?? [], weekdays: t.schedule?.weekdays ?? [], jitter_mins: t.schedule?.jitter_mins ?? 0 },
    source: "云端 · " + (t.device_name || "其他设备"), zone: t.timezone, ts: t.next_run_at, label: undefined })));
  const upcoming = rows.filter(t => t.enabled && t.ts && t.ts * 1000 > now.getTime()).sort((a, b) => a.ts! - b.ts!)[0];
  // 只提醒调度器已确认的下一次时间，暂停和交接中的任务不会进入 upcoming。
  const soon = upcoming?.ts && upcoming.ts * 1000 - now.getTime() <= 5 * 60000;
  usePageScene(active && !reviewing, "plan", "schedule", soon ? String(upcoming.ts) : "",
    soon ? "有任务即将执行" : undefined);
  const localLabel = upcoming ? upcoming.label : status?.next_run;
  const parsed = splitNextRun(localLabel || "");
  const clock = parsed?.clock || displayTime(upcoming?.ts, now).slice(-5);
  const clockRef = useRef<HTMLElement>(null);
  const previousClock = useRef(clock);
  useLayoutEffect(() => {
    // 不插值出调度器没给过的时刻，读屏和画面始终展示同一个真实值。
    if (active && !reviewing && clock !== previousClock.current) {
      animateUI(clockRef.current, [{ opacity: .45, transform: "translateY(4px)" }, { opacity: 1, transform: "none" }], 320);
    }
    previousClock.current = clock;
  }, [active, reviewing, clock]);
  const title = upcoming || rows.find(t => t.enabled && t.label && t.label === localLabel);
  const nextName = title?.name || localLabel || (status ? "暂无计划" : "正在读取计划…");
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
  // 密集时点共用入口，避免多个按钮互相覆盖。准确时间仍可在时间表逐条查看。
  const groups: (typeof slots)[] = [];
  for (const slot of slots) {
    if (slot.reason || !Number.isFinite(slot.minute)) continue;
    const group = groups[groups.length - 1];
    if (group && slot.minute - group[0].minute < 52) group.push(slot);
    else groups.push([slot]);
  }
  const [subset, setSubset] = useState<number | null>(null);
  const selected = groups.find(group => group[0].minute === subset);
  function openGroup(minute: number) {
    setSubset(minute);
    setOpen(true);
  }
  let laneEnds: number[] = [];
  const brandMarkers = groups.map(group => {
    // A marker represents a short time window, so nearby logos no longer collide on the axis.
    const badgeWidth = group.length === 1 ? 34 : 58;
    const center = group[0].minute / MINUTES_PER_DAY * plotWidth;
    // 首尾标记会向轴内对齐，排布时也用实际边界，避免短轴上相邻入口重叠。
    const edge = center < badgeWidth / 2 ? "start" : center > plotWidth - badgeWidth / 2 ? "end" : "center";
    const left = edge === "start" ? center : edge === "end" ? center - badgeWidth : center - badgeWidth / 2;
    let lane = 0;
    while (laneEnds[lane] !== undefined && left < laneEnds[lane]! + 7) lane++;
    laneEnds[lane] = left + badgeWidth;
    return { group, lane, badgeWidth, edge };
  });
  const maxBrandLane = brandMarkers.reduce((max, marker) => Math.max(max, marker.lane), 0);
  return <section className={"schedule-board" + (showBrandMarkers ? " schedule-board-brands" : "")} aria-label="调度概览" data-period={sky === "auto" ? period : sky}>
    <Scenery />
    {replay ?? <>
    <div className="next-execution"><span><Clock3 size={14} /> 下次执行</span><strong ref={clockRef}>{clock || "—"}</strong></div>
    <div className="next-info">
      <b title={nextName}>{nextName}</b>
      <span>{title ? [title.source, clock ? context : localLabel].filter(Boolean).join(" · ") : "按计划自动运行"}</span>
    </div>
    <div className="valley-actions">
      <button type="button" className="agenda-open" aria-haspopup="dialog" onClick={() => { setSubset(null); setOpen(true); }}>
        <CalendarDays size={16} aria-hidden="true" />今日时间表<ChevronRight size={16} aria-hidden="true" />
      </button>
    </div>
    <div ref={plotRef} className={"day-plot" + (showBrandMarkers ? " day-plot-brands" : "")} style={showBrandMarkers ? { "--slot-margin": 42 + maxBrandLane * 23 + "px" } as CSSProperties : undefined} role="group" aria-label="今日计划时点，不含随机延迟和重试">
      <div className="day-elapsed" style={{ width: current }} />
      <time className="day-now" style={{ left: current }}><span>{now.toTimeString().slice(0, 5)}</span></time>
      {showBrandMarkers ? brandMarkers.map(({ group, lane, badgeWidth, edge }) => {
        const first = group[0];
        const label = group.length === 1
          ? group[0].time + " " + group[0].name + " · " + group[0].source
          : (group[0].time === group[group.length - 1].time ? group[0].time : group[0].time + "–" + group[group.length - 1].time) + "，共 " + group.length + " 项任务";
        const shift = edge === "start" ? "0%" : edge === "end" ? "-100%" : "-50%";
        return <button key={first.minute} className="day-slot day-slot-branded" style={{ left: position(first.minute), "--slot-rise": lane * 23 + "px", "--slot-shift": shift, "--slot-width": badgeWidth + "px" } as CSSProperties}
          aria-label={label} title={label} onClick={() => group.length === 1 ? onLocate(first.key) : openGroup(first.minute)}>
          <span className="day-slot-logos" aria-hidden="true">
            {group.slice(0, 1).map((slot, index) => <span key={slot.key + "-" + index} className="day-slot-brand" data-source={slot.source.startsWith("云端") ? "cloud" : "local"}>
              {slot.brand ? <SiteLogo brand={slot.brand} size="xs" /> : <span className="day-slot-fallback">{slot.name.trim().slice(0, 1) || "?"}</span>}
            </span>)}
            {group.length > 1 && <span className="day-slot-more">+{group.length - 1}</span>}
          </span>
        </button>;
      }) : groups.map(group => {
        const first = group[0];
        const label = group.map(s => s.time + " " + s.name + " · " + s.source).join("，");
        return <button key={first.minute} className="day-slot" style={{ left: position(first.minute) }}
          aria-label={label} title={label} onClick={() => group.length === 1 ? onLocate(first.key) : openGroup(first.minute)}>
          <span>{group.length > 1 && group.length}</span>
        </button>;
      })}
      <div className="axis-labels" aria-hidden="true">{[0,3,6,9,12,15,18,21,24].map(hour => <span key={hour}>{String(hour).padStart(2, "0")}</span>)}</div>
    </div>
    </>}
    {open && <PlanDrawer title="今日时间表" close={() => setOpen(false)}>
      <p className="hint">{now.toLocaleDateString("zh-CN")} · 按计划设定时点排列，不含随机延迟和重试。</p>
      {!slots.length && <p>今日暂无本时区计划</p>}
      {selected && <button className="btn btn-sm btn-ghost" onClick={() => setSubset(null)}>显示全天计划</button>}
      {(selected ?? slots).map((t, i) => <div className="agenda-row" key={i}><b>{t.time}</b><div>{t.name}<div className="hint">{t.source} {t.zone} {t.reason}</div></div>
        <button className="btn btn-ghost btn-sm" onClick={() => { setOpen(false); onLocate(t.key); }}>查看任务</button></div>)}
      {separate.length > 0 && <h3>其他时区及待同步计划</h3>}
      {separate.map((t, i) => <div className="agenda-row" key={i}><div>{t.name} · {t.source} {t.reason}
        <div className="hint">{t.zone || "时区待同步"} · {t.schedule.times.join(" / ") || "暂无时点"}</div></div></div>)}
      {last && <div className="drawer-result"><b>最近执行 · {last.task_name}</b><p>{last.time} · {runSummary(last)}</p></div>}
    </PlanDrawer>}
  </section>;
}

export function Scenery(){return <svg aria-hidden="true" className="workspace-scenery" viewBox="0 0 600 180" preserveAspectRatio="none">
 <defs><linearGradient id="haze" x2="0" y2="1"><stop stopColor="var(--mist, #f9b572)"/><stop offset="1" stopColor="#fff5d9"/></linearGradient><linearGradient id="hill" x2="1" y2=".1"><stop stopColor="#e29754" stopOpacity="0"/><stop offset=".9" stopColor="var(--hill, #ed995a)"/></linearGradient></defs>
 <g className="valley-sun"><circle cx="399" cy="77" r="106" fill="#fff6c9" opacity=".28"/><circle cx="399" cy="77" r="79" fill="#fff8de" opacity=".54"/><circle cx="399" cy="77" r="54" fill="#fff8df"/></g><path fill="url(#haze)" opacity=".85" d="M0 117 Q64 111 123 87 T222 83 Q269 102 318 76 T417 73 Q462 87 508 61 T600 41 V180H0Z"/>
 <path fill="url(#hill)" opacity=".6" d="M0 134 Q97 70 186 95 T337 97 Q422 121 481 82 T600 74 V180H0Z"/><path fill="url(#hill)" opacity=".48" d="M0 116 Q64 110 151 124 T332 111 Q438 104 492 117 T600 85V180H0Z"/>
 <path className="valley-stars" fill="currentColor" d="M232 25l2 6 5 2-5 2-2 6-2-6-5-2 5-2z M308 46l1 4 4 1-4 1-1 4-1-4-4-1 4-1z M504 38l2 5 4 1-4 2-2 5-1-5-5-2 5-1z"/>
 <g className="valley-birds" fill="none" stroke="#a46235" strokeWidth="1.6" strokeLinecap="round" opacity=".68"><path d="M244 45q6 -1 10 4q2 -6 9 -7M273 32q4 0 7 3q3 -5 8 -5M278 59q4 0 6 3q3 -4 7 -4"/></g></svg>}
