import { History } from "lucide-react";
import type { LastRun, TaskConfig } from "./api";
import { dailySlots, MINUTES_PER_DAY, splitNextRun } from "./scheduleTimeline";

const RULER_HOURS = [0, 6, 12, 18, 24];
const DATE_FORMAT = new Intl.DateTimeFormat("zh-CN", { month: "long", day: "numeric", weekday: "short" });
const CLOCK_FORMAT = new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

interface Props {
  now: Date;
  nextRun: string;
  last: LastRun | null;
  tasks: TaskConfig[];
}

function position(minute: number) {
  return `${(minute / MINUTES_PER_DAY) * 100}%`;
}

export default function ScheduleOverview({ now, nextRun, last, tasks }: Props) {
  const upcoming = splitNextRun(nextRun);
  const slots = dailySlots(tasks, now.getDay());
  const current = position(now.getHours() * 60 + now.getMinutes());
  const clock = CLOCK_FORMAT.format(now);

  return (
    <section className="schedule-board" aria-label="调度概览">
      <div className="schedule-board-body">
        <div className="next-execution">
          <h2>下次执行</h2>
          {upcoming ? (
            <>
              <p className="next-clock">{upcoming.clock}</p>
              <p className="next-context">{upcoming.context}</p>
            </>
          ) : <p className="next-message">{nextRun}</p>}
        </div>

        <figure className="day-ruler" aria-labelledby="day-ruler-title">
          <figcaption className="day-heading">
            <h2 id="day-ruler-title">今日时间表</h2>
            <span>{DATE_FORMAT.format(now).replace("周", " · 周")}</span>
          </figcaption>
          <div className="day-plot" aria-hidden="true">
            <div className="day-track">
              <span className="day-elapsed" style={{ width: current }} />
            </div>
            <div className="day-ticks" />
            {slots.map((slot) => (
              <span
                className="day-slot"
                key={slot.time}
                style={{ left: position(slot.minute) }}
                title={`${slot.time} · ${slot.names.join("、")}`}
              />
            ))}
            <span className="day-now" style={{ left: current }} />
            <div className="axis-labels">
              {RULER_HOURS.map((hour) => (
                <span key={hour} style={{ left: position(hour * 60) }}>
                  {String(hour).padStart(2, "0")}:00
                </span>
              ))}
            </div>
          </div>
          <div className="day-legend">
            <span><i className="slot-key" />{slots.length ? `${slots.length} 个设定时间` : "今日无设定时间"}</span>
            <span><i className="now-key" />当前 <time dateTime={clock}>{clock}</time></span>
          </div>
        </figure>
      </div>
      <div className="previous-execution">
        <span className="previous-label"><History size={15} aria-hidden="true" />最近执行</span>
        {last ? (
          <>
            <span className="previous-detail">{last.task_name || "刷步"} · {last.trigger} · {last.time}</span>
            <span className={last.failed === 0 ? "stage-ok" : "stage-warn"}>成功 {last.success} · 失败 {last.failed}</span>
          </>
        ) : <span className="previous-detail">尚未执行过</span>}
      </div>
    </section>
  );
}
