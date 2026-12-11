import { useState } from "react";
import { ChevronDown, Play, Trash2 } from "lucide-react";
import TimePicker from "./TimePicker";
import { JITTER_LIMIT, STEP_LIMIT } from "./normalize";
import {
  KIND_LABEL,
  type Schedule,
  type TaskConfig,
  type TaskStatus,
  specOf,
} from "./api";

const WEEK_LABELS = ["日", "一", "二", "三", "四", "五", "六"];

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
  /** 删除已进入待确认态：按钮要显式变成「确认删除」，否则用户会重复误点 */
  removeArmed?: boolean;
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
  removeArmed = false,
  onNotify,
}: Props) {
  const [open, setOpen] = useState(false);
  const [intervalHours, setIntervalHours] = useState(4);
  const spec = specOf(task);

  /** 时间点由 TimePicker 直接给出合法值，这里只负责落库，不再做字符串解析 */
  function setTimes(times: string[]) {
    onChangeSchedule({ times });
    onCommit();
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
    onCommit();
  }

  function fillInterval() {
    const step = intervalHours * 60;
    const out: string[] = [];
    for (let m = 8 * 60; m <= 22 * 60; m += step) {
      out.push(
        `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`
      );
    }
    setTimes(out);
    onNotify(`已按每 ${intervalHours} 小时填充 ${out.length} 个时间点`);
  }

  const weekdayText =
    task.schedule.weekdays.length === 7
      ? "每天"
      : task.schedule.weekdays.map((d) => `周${WEEK_LABELS[d]}`).join("、");
  const jitterText = task.schedule.jitter_mins > 0 ? `+0~${task.schedule.jitter_mins} 分` : "准点";
  const timeText = task.schedule.times.join(" / ");

  return (
    <div className="task">
      <div className="task-head">
        <div className="task-identity">
          <label className="switch">
            <input
              type="checkbox"
              role="switch"
              aria-label={`启用任务 ${task.name}`}
              checked={task.enabled}
              onChange={(e) => {
                onChange({ enabled: e.target.checked });
                onCommit();
              }}
            />
            <span className="track" />
          </label>
          <div className="task-main">
            <input
              className="task-name"
              value={task.name}
              onChange={(e) => onChange({ name: e.target.value })}
              onBlur={onCommit}
              aria-label="任务名称"
              title="任务名，可改"
            />
            <div className="task-tags">
              <span className="tag">{KIND_LABEL[task.kind]}</span>
              {task.enabled ? status?.has_retry && <span className="tag tag-warn">待重试</span> : <span className="task-paused">已暂停</span>}
            </div>
          </div>
        </div>
        <div className="task-meta">
          <span className={timeText ? "task-times" : "muted"} title={timeText || undefined}>
            {timeText || "未设置执行时间"}
          </span>
          {timeText && <span className="muted">{weekdayText} · {jitterText}</span>}
          {task.enabled && timeText && status && (
            <span className="task-next">下次 {status.next_run}</span>
          )}
        </div>
        <div className="task-actions">
          <button
            className="btn btn-ghost btn-sm"
            onClick={onRun}
            disabled={running || accountCount === 0 || !task.enabled}
            title={accountCount === 0 ? "先添加并启用账号" : "立即执行这个任务"}
          >
            <Play size={14} aria-hidden="true" />执行
          </button>
          <button
            className="icon-btn expand-task"
            title={open ? "收起设置" : "展开设置"}
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
          >
            <ChevronDown size={18} aria-hidden="true" />
          </button>
          {removeArmed ? (
            <button
              className="btn btn-danger btn-sm"
              title="确认删除任务"
              onClick={onRemove}
            >
              确认删除
            </button>
          ) : (
            <button className="icon-btn icon-danger" title="删除任务" onClick={onRemove}>
              <Trash2 size={16} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>

      {open && (
        <div className="task-body">
          <div className="field">
            <span>执行时间</span>
            <TimePicker
              times={task.schedule.times}
              onChange={setTimes}
              onNotify={onNotify}
            />
          </div>

          <div className="field">
            <span>生效星期</span>
            <div className="week-row">
              {WEEK_LABELS.map((label, d) => (
                <button
                  key={d}
                  className="week-pill"
                  aria-pressed={task.schedule.weekdays.includes(d)}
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
                aria-label="快速填充的时间间隔"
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
              <div className="field">
                <span>写入后回读校验</span>
                <div className="toggle-row">
                  <label className="switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label="写入后回读校验"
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
              </div>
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
              步数区间按执行时间折算，22:00 后使用完整区间。
            </p>
          )}
        </div>
      )}
    </div>
  );
}