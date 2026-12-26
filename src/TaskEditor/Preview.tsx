import { CalendarClock, CalendarDays, Cloud, Monitor, Clock3, Check, Undo2 } from "lucide-react";
import { Scenery } from "../ScheduleOverview";
import EditorYue, { type EditorPhase } from "./EditorYue";
import { weekdayText } from "../WeekdayPicker";
import { planToday, formatRange, parseHhmm24 } from "../zeppPlan";
import { Logo } from "./Catalog";

import type { Schedule, TaskKind, StepSettings } from "../api";
import { useEffect, useRef, useState } from "react";
import { previewSchedule } from "../timeEditor";
export function useSchedule(schedule: Schedule, enabled: boolean, cloud: boolean, timezone?: string) {
  const [time, setTime] = useState(() => new Date());
  useEffect(() => {
    const timer = setTimeout(() => setTime(new Date()), 60000 - (time.getTime() % 60000));
    return () => clearTimeout(timer);
  }, [time]);
  let now = time;
  if (cloud && timezone) {
    try {
      const parts = new Intl.DateTimeFormat("sv-SE", {
        timeZone: timezone,
        year: "numeric",
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
        hourCycle: "h23",
      }).format(time);
      now = new Date(parts.replace(" ", "T"));
    } catch {
      return { now, next: null };
    }
  }
  return { now, next: enabled ? previewSchedule(schedule, now) : null };
}
interface Props {
  phase: EditorPhase;
  siteId: string;
  kind: TaskKind;
  enabled: boolean;
  cloud: boolean;
  timezone?: string;
  schedule: Schedule;
  step?: StepSettings;
  taskId?: string;
  changes?: [string, string][];
  restore?: () => void;
  plans?: { id: string; user: string; times: string[] }[];
  error?: string;
  children?: React.ReactNode;
}

// 编辑已有任务时只响应实际时间变化。复用新建页的思考、一次指引和业务抢占规则。
function PreviewYue({ taskId, schedule, enabled, phase }: Pick<Props, "taskId" | "schedule" | "enabled" | "phase">) {
  const times = schedule.times.join(",");
  const previous = useRef({ taskId, times });
  const [settled, setSettled] = useState(false);
  useEffect(() => {
    const changed = previous.current.taskId === taskId && previous.current.times !== times;
    previous.current = { taskId, times };
    if (!taskId || !changed || !times || !enabled || phase !== "waitConfirm") return;
    const timer = window.setTimeout(() => setSettled(true), 180);
    return () => { window.clearTimeout(timer); setSettled(false); };
  }, [taskId, times, enabled, phase]);
  return <EditorYue phase={settled && phase === "waitConfirm" ? "ready" : phase} />;
}

export default function Preview(d: Props) {
  const { changes = [], restore, plans = [], error } = d;
  const { next, now } = useSchedule(d.schedule, d.enabled, d.cloud, d.timezone);
  const app = { id: d.siteId };
  const hr = Number(next?.time.slice(0, 2));
  const period = hr < 6 || hr >= 20 ? "night" : hr >= 17 ? "sunset" : hr >= 11 ? "noon" : "morning";
  const times = d.schedule.times;
  const steps = d.step && next && !error ? planToday({ settings: d.step, schedule: d.schedule, now, taskId: d.taskId }) : null;
  const many = plans.length > 1;
  const rows = changes.length
    ? changes
    : many
      ? plans.map((p) => [p.user, p.times.join(" / ")])
      : steps
        ? steps.slots.map((slot) => [
            slot.time,
            slot.skip ||
              (slot.addLo != null ? "+" + formatRange(slot.addLo, slot.addHi ?? slot.addLo) : formatRange(slot.lo, slot.hi, slot.exact)),
          ])
        : null;
  const once = d.kind === "manual-checkin";
  const details =
    app.id === "agentrouter"
      ? "只核验到账，读取余额与签到流水，不领取奖励。"
      : app.id === "agentrouter-claim"
        ? "先查流水，未到账才登录领取。"
        : once
          ? "到点通知你，自行完成签到。"
          : app.id === "agentrouter.daily-login"
            ? "在本机浏览器中核对签到流水。"
            : d.kind === "site-checkin" && !d.cloud
              ? "完成站点验证后按计划签到。"
              : d.cloud
                ? "云端接管计划，电脑关机也能执行。"
                : "请在执行时保持电脑开机、服务运行。";
  const markers: string[] = [];
  for (const time of times) {
    const last = markers[markers.length - 1];
    if (!last || parseHhmm24(time)! - parseHhmm24(last)! > 180) markers.push(time);
  }
  return (
    <aside className="ed-preview create-preview" aria-label="执行预览" aria-live="polite">
      <div className="ed-scenery" data-period={period}>
        <Scenery />
        <div className="ed-pet">
          <PreviewYue taskId={d.taskId} schedule={d.schedule} enabled={d.enabled} phase={d.phase} />
        </div>
        <small>
          <CalendarClock size={15} />
          {many ? "首个账号计划" : once ? "下次提醒" : "下次执行"}
        </small>
        <strong key={next?.time}>{!d.enabled ? "已暂停" : next?.time || "--:--"}</strong>
        <span>
          {!d.enabled
            ? "恢复后按计划执行"
            : next
              ? next.day +
                (d.cloud && d.kind === "daily-checkin" ? " · 北京时间" : "") +
                " · " +
                (next.delay ? "延迟 0–" + next.delay + " 分钟" : "准点")
              : "请设置执行时间"}
        </span>
        <div className="ed-axis">
          {[0, 6, 12, 18, 24].map((n) => (
            <i key={n} style={{ left: (n / 24) * 100 + "%" }}>
              {("0" + n).slice(-2)}
            </i>
          ))}
          {d.enabled &&
            markers.map((t, i) => (
              <div key={i} title={t} style={{ left: parseHhmm24(t)! / 14.4 + "%" }}>
                <Logo app={app} small />
              </div>
            ))}
        </div>
      </div>
      <div className="ed-details">
        {rows ? (
          <>
            <h4>
              {changes.length ? "本次修改" : many ? "按账号创建" : "预计步数"}
              {changes.length > 0 && (
                <button type="button" className="ed-link push" onClick={restore}>
                  <Undo2 size={14} />
                  恢复原设置
                </button>
              )}
            </h4>
            {rows.map(([k, v], i) => (
              <div key={i}>
                <span>{k}</span>
                <b>{v}</b>
              </div>
            ))}
            {steps && !changes.length && !many && (
              <p>{d.step?.step_mode === "incremental" ? "以已有 0 步估算追加量。" : "各时点为目标总步数，不累加。"}</p>
            )}
            {many && !changes.length && <p>按账号拆分，跨午夜的时点会跳过；全部跨日则沿用原时间表。</p>}
          </>
        ) : (
          <>
            <div>
              <span>
                <CalendarDays />
                重复
              </span>
              <b>{weekdayText(d.schedule.weekdays)}</b>
            </div>
            <div>
              <span>
                <Clock3 />
                执行频率
              </span>
              <b>{times.length} 次 / 天</b>
            </div>
            <div>
              <span>{d.cloud ? <Cloud /> : <Monitor />}执行位置</span>
              <b>{d.cloud ? "云端" : "本地"}</b>
            </div>
            <p>
              <Check size={15} />
              {details}
            </p>
          </>
        )}
        {rows && !changes.length && (
          <small>
            {weekdayText(d.schedule.weekdays)} · {times.length} 次 / 天
          </small>
        )}
        {d.children}
      </div>
    </aside>
  );
}
