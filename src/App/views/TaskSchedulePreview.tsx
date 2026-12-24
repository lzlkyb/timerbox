import { useEffect, useState } from "react";
import { CalendarDays, Clock3, Shuffle, Footprints, CalendarClock, Repeat2 } from "lucide-react";
import type { DailySite, Schedule, TaskKind } from "../../api";
import { previewSchedule } from "../../timeEditor";
import { planToday, formatRange, stepModeLabel, type StepSettings } from "../../zeppPlan";
import { weekdayText } from "../../WeekdayPicker";

// 时针、分针对应下一次计划时间。插画不表示已经执行。
function Dial({ time }: { time: string }) {
  const [h, m] = time.split(":").map(Number);
  return (
    <svg className="dial" aria-hidden="true" viewBox="0 0 130 130">
      <circle cx="65" cy="65" r="62" fill="none" stroke="#c59039" strokeOpacity=".28" strokeDasharray="1 5" />
      <circle cx="65" cy="65" r="54" fill="#ffcd77" />
      <circle cx="65" cy="65" r="48" fill="#fffbf2" />
      {Array.from({ length: 60 }, (_, i) => (
        <path
          key={i}
          transform={"rotate(" + i * 6 + " 65 65)"}
          d={i % 5 ? "M65 22v2" : "M65 22v5"}
          stroke={i % 5 ? "#d3be98" : "#835723"}
          strokeWidth={i % 5 ? 1 : 2}
          strokeLinecap="round"
        />
      ))}
      <path
        d="M65 65V41"
        transform={"rotate(" + (h * 30 + m * 0.5) + " 65 65)"}
        stroke="#422f1e"
        strokeWidth="5"
        strokeLinecap="round"
      />
      <path
        d="M65 65V31"
        transform={"rotate(" + m * 6 + " 65 65)"}
        stroke="#422f1e"
        strokeWidth="3.5"
        strokeLinecap="round"
      />
      <circle cx="65" cy="65" r="4" fill="#e68e21" />
    </svg>
  );
}

export default function TaskSchedulePreview({
  schedule,
  step,
  kind,
  dailySite,
  count,
  error,
}: {
  schedule: Schedule;
  step?: StepSettings;
  kind: TaskKind;
  dailySite: DailySite;
  count: number;
  error: string | null;
}) {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const id = setTimeout(() => setNow(new Date()), 60000 - (now.getTime() % 60000));
    return () => clearTimeout(id);
  }, [now]);
  const next = previewSchedule(schedule, now);
  const slot = step && next && !error && planToday({ settings: step, schedule, now }).slots[0];
  const detail = kind === "site-checkin" ? "绑定账号后，本机按计划签到。"
    : kind === "manual-checkin" ? "提醒你自行签到，完成后手动确认。"
    : dailySite === "agentrouter" ? "只核验到账，不领取。"
    : "授权后，本机按计划自动签到。";
  return (
    <aside className="create-preview" aria-label="执行预览" aria-live="polite">
      <div className="create-next">
        <div>
          <CalendarClock size={16} />
          {step && count > 1 && step.stagger_mins ? "首个账号计划" : "下次计划"}
        </div>
        <strong>{next?.time ?? "--:--"}</strong>
        <small>{next?.day ?? "请设置执行时间"}</small>
        {next && <Dial time={next.time} />}
      </div>
      <dl>
        <div>
          <dt>
            <Repeat2 />
            重复周期
          </dt>
          <dd>{weekdayText(schedule.weekdays)}</dd>
        </div>
        <div>
          <dt>
            <Clock3 />
            执行频次
          </dt>
          <dd>{schedule.times.length} 次 / 天</dd>
        </div>
        <div>
          <dt>
            <Shuffle />
            随机延迟
          </dt>
          <dd>{next?.delay ? "0–" + next.delay + " 分钟" : next ? "准点" : "—"}</dd>
        </div>
      </dl>
      <div className="create-estimate">
        {step ? (
          <>
            <span>
              <Footprints size={16} />
              {count > 1 ? "首个账号预计步数" : "下次预计步数"}
            </span>
            <strong>{slot ? slot.skip || formatRange(slot.lo, slot.hi, slot.exact) : "—"}</strong>
            {slot && !slot.skip && <small>{slot.note || (step.step_mode === "range" && step.ramp_floor_pct < 100
              ? step.ramp_end + " 前按执行时刻折算步数。"
              : step.step_mode === "incremental" ? "按已有 0 步估算，实际以执行时为准。" : stepModeLabel(step.step_mode))}</small>}
          </>
        ) : (
          <>
            <span>
              <CalendarDays size={16} />
              执行方式
            </span>
            <p>{detail}</p>
          </>
        )}
      </div>
    </aside>
  );
}
