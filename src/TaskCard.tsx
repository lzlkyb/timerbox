import { useState } from "react";
import {
  KIND_LABEL,
  type Schedule,
  type TaskConfig,
  type TaskStatus,
  specOf,
} from "./api";

const TIME_RE = /^([01]?\d|2[0-3]):[0-5]\d$/;
const WEEK_LABELS = ["日", "一", "二", "三", "四", "五", "六"];
const STEP_LIMIT = 100_000;
const JITTER_LIMIT = 30;
export { STEP_LIMIT, JITTER_LIMIT };

/** 输入框读数：清空或非法时保留原值，避免存入 NaN / 0 */
function readNumber(raw: string, fallback: number): number {
  // Number("") 是 0 而不是 NaN，直接判断会让「清空输入框」变成「设为 0」
  if (raw.trim() === "") return fallback;
  const v = Number(raw);
  return Number.isFinite(v) ? v : fallback;
}

interface Props {
  task: TaskConfig;
  status?: TaskStatus;
  running: boolean;
  accountCount: number;
  onChange: (patch: Partial<TaskConfig>) => void;
  onCommit: () => void;
  onChangeSchedule: (patch: Partial<Schedule>) => void;
  onRun: () => void;
  onRemove: () => void;
  onNotify: (msg: string) => void;
}

export default function TaskCard({
  task,
  status,
  running,
  accountCount,
  onChange,
  onCommit,
  onChangeSchedule,
  onRun,
  onRemove,
  onNotify,
}: Props) {
  const [open, setOpen] = useState(false);
  const [draftTimes, setDraftTimes] = useState(task.schedule.times.join(", "));
  const [intervalHours, setIntervalHours] = useState(4);
  const spec = specOf(task);

  function commitTimes() {
    const raw = draftTimes
      .split(/[,，\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const bad = raw.filter((t) => !TIME_RE.test(t));
    if (bad.length > 0) {
      onNotify(`时间格式不对：${bad.join("、")}（要用 HH:MM，例如 08:30）`);
      return;
    }
    const times = Array.from(new Set(raw.map((t) => t.padStart(5, "0")))).sort();
    setDraftTimes(times.join(", "));
    onChangeSchedule({ times });
    onCommit();
    onNotify(
      times.length > 0
        ? `「${task.name}」执行时间已更新为 ${times.join(" / ")}`
        : `「${task.name}」已清空执行时间，不会自动执行`
    );
  }

  function toggleWeekday(d: number) {
    const has = task.schedule.weekdays.includes(d);
    const next = has
      ? task.schedule.weekdays.filter((x) => x !== d)
      : [...task.schedule.weekdays, d].sort((a, b) => a - b);
    // 一天都不选等于永不执行，前端先拦一次给出明确提示（后端还会兜底成每天）
    if (next.length === 0) {
      onNotify("至少要选一天，否则不会自动执行");
      return;
    }
    onChangeSchedule({ weekdays: next });
  }

  function fillInterval() {
    const step = intervalHours * 60;
    const out: string[] = [];
    for (let m = 8 * 60; m <= 22 * 60; m += step) {
      out.push(
        `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`
      );
    }
    setDraftTimes(out.join(", "));
    onChangeSchedule({ times: out });
    onNotify(`已按每 ${intervalHours} 小时填充 ${out.length} 个时间点`);
  }

  const weekdayText =
    task.schedule.weekdays.length === 7
      ? "每天"
      : task.schedule.weekdays.map((d) => WEEK_LABELS[d]).join("、");
  const jitterText = task.schedule.jitter_mins > 0 ? `+0~${task.schedule.jitter_mins} 分` : "准点";

  return (
    <div className={`task ${task.enabled ? "" : "disabled"}`}>
      <div className="task-head">
        <label className="switch">
          <input
            type="checkbox"
            checked={task.enabled}
            onChange={(e) => {
              onChange({ enabled: e.target.checked });
              onCommit();
            }}
          />
          <span className="track" />
        </label>

        <div className="task-main">
          <div className="task-title">
            <input
              className="task-name"
              value={task.name}
              onChange={(e) => onChange({ name: e.target.value })}
              onBlur={onCommit}
              title="任务名，可改"
            />
            <span className="tag">{KIND_LABEL[task.kind]}</span>
            {status?.has_retry && <span className="tag tag-warn">待重试</span>}
          </div>
          <div className="task-meta">
            <span className="muted">
              {task.schedule.times.length > 0
                ? `${task.schedule.times.join(" / ")} · ${weekdayText} · ${jitterText}`
                : "未设置执行时间"}
            </span>
            <span className="task-next">{status?.next_run ?? "计算中…"}</span>
          </div>
        </div>

        <button
          className="btn btn-ghost btn-sm"
          onClick={onRun}
          disabled={running || accountCount === 0 || !task.enabled}
          title={accountCount === 0 ? "先添加账号" : "立即执行这个任务"}
        >
          执行
        </button>
        <button className="icon-btn" title="展开设置" onClick={() => setOpen((v) => !v)}>
          {open ? "▴" : "▾"}
        </button>
        <button className="icon-btn" title="删除任务" onClick={onRemove}>
          ×
        </button>
      </div>

      {open && (
        <div className="task-body">
          <label className="field">
            <span>执行时间（本地时间，逗号分隔）</span>
            <div className="field-row">
              <input value={draftTimes} onChange={(e) => setDraftTimes(e.target.value)} />
              <button className="btn btn-ghost" onClick={commitTimes}>
                应用
              </button>
            </div>
          </label>

          <div className="field">
            <span>生效星期</span>
            <div className="week-row">
              {WEEK_LABELS.map((label, d) => (
                <button
                  key={d}
                  className={`week-pill ${task.schedule.weekdays.includes(d) ? "on" : ""}`}
                  onClick={() => toggleWeekday(d)}
                  title={`周${label}`}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <div className="field">
            <span>按间隔快速填充</span>
            <div className="field-row">
              <select
                value={intervalHours}
                onChange={(e) => setIntervalHours(Number(e.target.value))}
              >
                {[2, 3, 4, 6].map((h) => (
                  <option key={h} value={h}>
                    每 {h} 小时
                  </option>
                ))}
              </select>
              <button className="btn btn-ghost" onClick={fillInterval}>
                填充 08:00–22:00
              </button>
            </div>
          </div>

          <div className="field-grid">
            <label className="field">
              <span>定时抖动（分钟，0=准点）</span>
              <input
                type="number"
                min={0}
                max={JITTER_LIMIT}
                value={task.schedule.jitter_mins}
                onBlur={onCommit}
                onChange={(e) =>
                  onChangeSchedule({
                    jitter_mins: readNumber(
                      e.target.value,
                      task.schedule.jitter_mins
                    ),
                  })
                }
              />
            </label>

            {spec.kind === "zepp-step" && (
              <label className="field">
                <span>写入后回读校验</span>
                <div className="toggle-row">
                  <label className="switch">
                    <input
                      type="checkbox"
                      checked={spec.verify}
                      onChange={(e) => {
                        onChange({ verify: e.target.checked });
                        onCommit();
                      }}
                    />
                    <span className="track" />
                  </label>
                  <span className="muted">{spec.verify ? "已开启" : "已关闭"}</span>
                </div>
              </label>
            )}
          </div>

          {spec.kind === "zepp-step" && (
            <div className="field-grid">
              <label className="field">
                <span>最小步数</span>
                <input
                  type="number"
                  min={0}
                  max={STEP_LIMIT}
                  value={spec.min_step}
                  onBlur={onCommit}
                  onChange={(e) =>
                    onChange({
                      min_step: readNumber(e.target.value, spec.min_step),
                    })
                  }
                />
              </label>
              <label className="field">
                <span>最大步数</span>
                <input
                  type="number"
                  min={0}
                  max={STEP_LIMIT}
                  value={spec.max_step}
                  onBlur={onCommit}
                  onChange={(e) =>
                    onChange({
                      max_step: readNumber(e.target.value, spec.max_step),
                    })
                  }
                />
              </label>
            </div>
          )}

          {spec.kind === "zepp-step" && (
            <p className="hint">
              步数按时辰放缩（下限 0.6 倍，保证全天过 1w），22 点后满值。
              账号需在 Zepp Life 中绑定微信/支付宝，否则成功但步数不同步。
            </p>
          )}
        </div>
      )}
    </div>
  );
}