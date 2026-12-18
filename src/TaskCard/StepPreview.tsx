import { useEffect, useState } from "react";
import { stepModeLabel, formatRange, formatCompactRange, planToday, type StepSettings } from "../zeppPlan";
import { whileVisible } from "../panelActivity";
import type { Schedule } from "../api";

interface Props {
  settings: StepSettings;
  schedule: Schedule;
  taskId?: string;
  /** 折叠态只输出紧凑文字，不渲染时间线 */
  compact?: boolean;
  /** 今天已知的当前步数（可选：来自最近一次成功回执） */
  current?: number | null;
}

/**
 * 按分钟走的「现在」，只在组件挂载期间存在，不把整棵应用树跟着重渲。
 * 编辑预览要求随草稿实时刷新，时间本身每分钟变一次就够了。
 */
function useNow(intervalMs = 30_000): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => whileVisible(() => setNow(new Date()), intervalMs), [intervalMs]);
  return now;
}

/** 折叠态：紧挨下次时间显示的一行「约 X–Y 步」。 */
export function StepCompact({ settings, schedule, taskId, current }: Props) {
  const now = useNow();
  const plan = planToday({ settings, schedule, now, taskId, current });
  const first = plan.slots[0];
  if (!first || first.skip) return null;
  const text = plan.nextIsTomorrow
    ? `明天 ${formatCompactRange(first.lo, first.hi, first.exact)}`
    : formatCompactRange(first.lo, first.hi, first.exact);
  return <span className="step-compact" title="按当前设置预测这次会写入的步数（实际含随机）">{text}</span>;
}

/** 编辑区：一行摘要 + 可展开的今日时间线。 */
export default function StepPreview({ settings, schedule, taskId, current }: Props) {
  const now = useNow();
  const [open, setOpen] = useState(false);
  const plan = planToday({ settings, schedule, now, taskId, current });
  const first = plan.slots[0];
  const mode = stepModeLabel(settings.step_mode);

  let summary: string;
  if (!first) {
    summary = "今天没有可执行的时间点，请检查执行时间与重复星期";
  } else if (first.skip) {
    summary = `${plan.nextIsTomorrow ? "明天" : "下次"} ${first.time} 将跳过：${first.skip}`;
  } else {
    const when = plan.nextIsTomorrow ? `明天 ${first.time}` : `下次 ${first.time}`;
    const what = slotValue(first, settings);
    summary = `${when}（${mode}）${what}`;
  }
  const tail = plan.finalHi !== null && !plan.nextIsTomorrow
    ? ` · 今日结束预计 ${plan.finalExact ? "约 " : ""}${formatRange(plan.finalHi, plan.finalHi, settings.step_mode === "fixed" || (settings.step_mode === "incremental" && settings.daily_goal > 0))}`
    : "";

  return (
    <div className="step-preview" role="status" aria-live="polite">
      <div className="step-preview-head">
        <p className="step-preview-line">
          <strong>{summary}</strong>
          {tail && <span>{tail}</span>}
        </p>
        {plan.slots.length > 0 && (
          <button type="button" className="btn btn-ghost btn-sm" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? "收起今日计划" : `今日计划（剩余 ${plan.plannedCount} 次）`}
          </button>
        )}
      </div>
      {open && plan.slots.length > 0 && (
        <div className="step-timeline">
          <ol>
            {plan.slots.map((p, i) => (
              <li key={i} className={p.skip ? "is-skip" : i === 0 ? "is-next" : ""}>
                <span className="step-time">{p.tomorrow ? "明天 " : ""}{p.time}</span>
                <span className="step-mode">{stepModeLabel(settings.step_mode)}</span>
                <span className="step-value">
                  {p.skip ? `将跳过：${p.skip.replace(/^将跳过：/, "")}` : slotValue(p, settings)}
                </span>
                {i === 0 && !p.skip && !p.tomorrow && <span className="step-tag">下次</span>}
              </li>
            ))}
          </ol>
          {plan.hidden > 0 && <p className="hint">还有 {plan.hidden} 次未列出</p>}
          {plan.finalHi !== null && (
            <p className="step-final">今日结束预计 {formatRange(plan.finalHi, plan.finalHi)}（按每次上界估算）</p>
          )}
          {plan.notes.map((n) => <p key={n} className="hint">{n}</p>)}
        </div>
      )}
    </div>
  );
}

/** 一个计划点的文字：区间 / 追加 / 每日目标进度。 */
function slotValue(p: { lo: number; hi: number; exact: boolean; addLo?: number; addHi?: number; from?: number; to?: number; note?: string }, s: StepSettings): string {
  if (s.step_mode === "incremental" && s.daily_goal > 0 && p.from !== undefined && p.to !== undefined) {
    return `+${new Intl.NumberFormat("zh-CN").format(p.to - p.from)}，进度 ${new Intl.NumberFormat("zh-CN").format(p.from)}→${new Intl.NumberFormat("zh-CN").format(p.to)}`;
  }
  if (s.step_mode === "incremental" && p.addLo !== undefined && p.addHi !== undefined) {
    const f = new Intl.NumberFormat("zh-CN");
    const add = p.addLo === p.addHi ? `+${f.format(p.addLo)}` : `+${f.format(p.addLo)}–${f.format(p.addHi)}`;
    return `${add} 步（→ ${f.format(p.lo)}–${f.format(p.hi)} 步）`;
  }
  if (s.step_mode === "incremental" && p.note) return p.note;
  return formatRange(p.lo, p.hi, p.exact);
}
