import { useEffect, useState } from "react";
import { CalendarDays, Clock3, CalendarClock } from "lucide-react";
import type { DailySite, Schedule, TaskKind } from "../../api";
import { previewSchedule } from "../../timeEditor";
import { planToday, formatRange, type StepSettings } from "../../zeppPlan";
import { shiftHhmm } from "../../zeppPresets";
import { CreateLogo } from "./CreateSitePicker";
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

interface Props {
  schedule: Schedule;
  step?: StepSettings;
  kind: TaskKind;
  dailySite: DailySite;
  plans: { id: string; user: string; times: string[] }[];
  error?: string;
  updating: boolean;
  siteId?: string;
  label?: string;
  siteLogin: boolean;
  warning: string | null;
}

function executionText({ kind, dailySite, siteId, siteLogin, label }: Props) {
  if (kind === "manual-checkin") return "收到通知后，前往 " + label + " 自行签到，再回到任务卡确认。";
  if (kind === "site-checkin") {
    if (siteId === "agentrouter.daily-login") return siteLogin
      ? "由你完成站内登录，本机只定时核对今日流水。"
      : "绑定后按计划重新登录，核对今日奖励流水。";
    return "完成站点验证后按计划签到。";
  }
  if (dailySite === "agentrouter") return "只核验到账，读取余额与签到流水，不领取奖励。";
  if (dailySite === "agentrouter-claim") return "先核对流水，未到账才登录领取。";
  return "授权成功后按计划自动签到。";
}

export default function TaskSchedulePreview(props: Props) {
  const { schedule, step, kind, plans, error, updating, label, siteId, warning } = props;
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const id = setTimeout(() => setNow(new Date()), 60000 - (now.getTime() % 60000));
    return () => clearTimeout(id);
  }, [now]);
  const next = previewSchedule(schedule, now);
  const plan = step && next && !error ? planToday({ settings: step, schedule, now }) : null;
  const multiple = plans.length > 1;
  // 时点已排序。最后一个账号连最早的时点都跨日时，后端会为该账号保留原时间表。
  const hasFallback = multiple && step && schedule.times.length > 0 &&
    shiftHhmm(schedule.times[0], (plans.length - 1) * step.stagger_mins) === null;
  const heading = updating ? "原任务安排" : kind === "manual-checkin" ? "下次提醒"
    : multiple && step?.stagger_mins ? "首个账号计划" : "下次计划";
  return (
    <aside className={multiple ? "create-preview is-multiple" : "create-preview"} aria-label="执行预览" aria-live="polite">
      <div className="create-next">
        <div>
          <h4><CalendarClock size={16} />{heading}</h4>
          <strong>{next?.time ?? "--:--"}</strong>
          <small>{next?.day ?? "请设置执行时间"}</small>
        </div>
        {next && <Dial time={next.time} />}
      </div>
      <dl>
        <div><dt><CalendarDays />{weekdayText(schedule.weekdays)}</dt><dd>{schedule.times.length} 次 / 天</dd></div>
        <div><dt><Clock3 />随机延迟</dt><dd>{next?.delay ? "0–" + next.delay + " 分钟" : next ? "准点" : "—"}</dd></div>
      </dl>
      {step ? <>
        <div className="create-estimate">
          <h4>预计步数<small>{plan && (plan.nextIsTomorrow ? "下次" : "今天剩余")}</small></h4>
          {plan ? plan.slots.map((slot) => (
            <div className="create-slot" key={slot.time}>
              <span>{slot.time}</span>
              <b>{slot.skip || (slot.addLo != null && slot.addHi != null
                ? "+" + formatRange(slot.addLo, slot.addHi)
                : formatRange(slot.lo, slot.hi, slot.exact))}</b>
            </div>
          )) : <small>请先检查时间和目标。</small>}
          {plan && plan.hidden > 0 && <small>还有 {plan.hidden} 个时点</small>}
          <small>{step.step_mode === "incremental" ? "按已有 0 步估算，执行时重新计算。" : "各时点显示目标总步数，不累加。"}</small>
        </div>
        {multiple && <div className="create-estimate">
          <h4>按账号创建</h4>
          {plans.map((item) => <div className="create-slot" key={item.id}>
            <span>{item.user}</span><b>{item.times.join(" / ") || "—"}</b>
          </div>)}
          {plans.some((item) => item.times.length < schedule.times.length) && <small>错峰后跨午夜的时点会跳过。</small>}
          {hasFallback && <small>错峰后所有时点都跨午夜的账号沿用原时间表。</small>}
        </div>}
      </> : <div className="create-estimate">
        <h4>{siteId && <CreateLogo id={siteId} />}{label ?? "执行方式"}</h4>
        <p>{executionText(props)}</p>
        {updating && <small>保留原时间与启用状态，不新增任务。</small>}
        {kind === "daily-checkin" && siteId?.startsWith("agentrouter") && <small>新任务仅支持本机执行。</small>}
        {warning && <p className="create-warning">{warning}</p>}
      </div>}
    </aside>
  );
}
