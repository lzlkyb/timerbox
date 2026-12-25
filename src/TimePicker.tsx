import { useId, useLayoutEffect, useRef, useState } from "react";
import { Check, Pencil, Plus, X } from "lucide-react";
import { parseTimes } from "./timeEditor";
import "./TimePicker.css";

const pad = (n: number) => String(n).padStart(2, "0");
/** 常用分钟档：5 分钟一档，一屏点完；其它分钟直接键盘输入 */
const QUICK_MINUTES = Array.from({ length: 12 }, (_, i) => pad(i * 5));

interface Props {
  times: string[];
  onChange: (times: string[]) => void;
  onNotify: (msg: string) => void;
}

// 任务卡的 onChange 会立即落盘，键入中的草稿要等用户明确应用。
export default function TimePicker({ times, onChange }: Props) {
  const [draft, setDraft] = useState<string | null>(null);
  function commit(next: string[]) {
    setDraft(null);
    onChange(next);
  }
  return (
    <TimeEditor
      value={draft ?? times.join(" ")}
      onInput={setDraft}
      onChange={commit}
      onCancel={draft === null ? undefined : () => setDraft(null)}
    />
  );
}

interface EditorProps {
  value: string;
  onInput: (value: string) => void;
  onChange: (times: string[]) => void;
  onCancel?: () => void;
  required?: boolean;
  /** 新建任务先展示时点，按需切换到输入框。任务详情仍直接编辑。 */
  compact?: boolean;
  onPickingChange?: (open: boolean) => void;
}

/** 只收数字，最多两位；途中允许为空或一位，失焦时再补齐 */
function digitsOnly(raw: string) {
  return raw.replace(/\D/g, "").slice(0, 2);
}

function inRange(value: string, max: number) {
  return value !== "" && Number(value) <= max;
}

export function TimeEditor({ value, onInput, onChange, onCancel, required, compact, onPickingChange }: EditorProps) {
  const [hour, setHour] = useState("08");
  const [minute, setMinute] = useState("30");
  const [picking, setPicking] = useState(false);
  const [replacing, setReplacing] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const editorRef = useRef<HTMLDivElement>(null);
  const hourRef = useRef<HTMLInputElement>(null);
  const minuteRef = useRef<HTMLInputElement>(null);
  const hint = useId();
  const panelId = useId();
  const { times, error, duplicates } = parseTimes(value);
  const problem = error || (required && !times.length ? "请至少设置一个执行时间。" : "");
  const expanded = editing || !!problem;
  useLayoutEffect(() => {
    if (!compact || !expanded) return;
    const field = picking ? hourRef.current : editorRef.current?.querySelector("textarea");
    field?.focus({ preventScroll: true });
    if (picking) hourRef.current?.select();
    editorRef.current?.scrollIntoView?.({ block: "start" });
  }, [compact, expanded, picking]);
  const hourOk = inRange(hour, 23);
  const minuteOk = inRange(minute, 59);
  const candidate = hourOk && minuteOk ? `${pad(Number(hour))}:${pad(Number(minute))}` : null;
  const exists = candidate !== null && times.includes(candidate);
  const hourError = hour !== "" && !hourOk;
  const minuteError = minute !== "" && !minuteOk;

  function pick(open: boolean, time: string | null = null) {
    setReplacing(time);
    setPicking(open);
    onPickingChange?.(open);
    if (time) {
      setHour(time.slice(0, 2));
      setMinute(time.slice(3));
    }
  }

  function update(next: string[]) {
    if (compact && !next.length) setEditing(true);
    if (onCancel) onInput(next.join(" "));
    else onChange(next);
  }

  // 失焦时把 "8" 补成 "08"；越界值原样保留，继续显示错误提示
  function normalizePart(set: (v: string) => void, raw: string, max: number) {
    if (raw !== "" && Number(raw) <= max) set(pad(Number(raw)));
  }

  function addCandidate() {
    if (!candidate || exists) return;
    // 确认后才替换，取消或重复时保留原时点。
    update([...times.filter((time) => time !== replacing), candidate].sort());
    if (compact) {
      pick(false);
      setEditing(false);
    }
  }

  return (
    <div className="time-picker time-editor" ref={editorRef}>
      {compact && <div className="create-line">
        <h3>执行时间</h3>
        <button type="button" className="create-link" aria-expanded={expanded} disabled={!!problem && !picking}
          onClick={() => { pick(false); setEditing(!expanded); }}>
          {expanded ? <><Check size={14} />{picking ? "取消修改" : "完成编辑"}</> : <><Pencil size={14} />批量编辑</>}
        </button>
      </div>}
      {(!compact || expanded) && <>
      {(!compact || !picking) && <div className="time-input-row">
        <textarea
          rows={1}
          aria-label="执行时间"
          aria-describedby={hint}
          aria-invalid={!!problem}
          placeholder="08:30 12:39 22:49"
          spellCheck={false}
          value={value}
          onChange={(event) => {
            if (compact) setEditing(true);
            onInput(event.target.value);
          }}
        />
        <button type="button" className="btn btn-ghost" disabled={compact && !!error} aria-expanded={picking} aria-controls={panelId} onClick={() => pick(!picking)}>
          <Plus size={15} aria-hidden="true" />逐个添加
        </button>
      </div>}
      <p className="hint" id={hint} role={problem ? "alert" : undefined}>
        {compact && picking ? (replacing ? "修改 " + replacing + "，其他时点保持不变" : "选择要添加的时间") :
          problem || <>可粘贴多个时间，用空格、逗号或换行分隔。{!!duplicates && `已合并 ${duplicates} 个重复时点。`}</>}
      </p>
      {picking && (
        <div className="time-panel" id={panelId} role="group" aria-label="逐个添加执行时间">
          <div className="time-fields">
            <label className="time-field">
              <span className="time-field-label">小时</span>
              <input
                ref={hourRef}
                className="time-part"
                inputMode="numeric"
                autoComplete="off"
                maxLength={2}
                aria-label="小时"
                aria-invalid={hourError}
                placeholder="08"
                value={hour}
                onChange={(event) => {
                  const next = digitsOnly(event.target.value);
                  setHour(next);
                  // 同步切换焦点会在 React 提交新值前触发失焦，因此下方直接读取输入框。
                  if (next.length === 2) {
                    minuteRef.current?.focus();
                    minuteRef.current?.select();
                  }
                }}
                onBlur={(event) => normalizePart(setHour, event.currentTarget.value, 23)}
              />
            </label>
            <span className="time-colon" aria-hidden="true">:</span>
            <label className="time-field">
              <span className="time-field-label">分钟</span>
              <input
                ref={minuteRef}
                className="time-part"
                inputMode="numeric"
                autoComplete="off"
                maxLength={2}
                aria-label="分钟"
                aria-invalid={minuteError}
                placeholder="30"
                value={minute}
                onChange={(event) => setMinute(digitsOnly(event.target.value))}
                onBlur={() => normalizePart(setMinute, minute, 59)}
              />
            </label>
          </div>
          {(hourError || minuteError) && (
            <p className="hint" role="alert">
              {hourError ? "小时请填 00–23。" : "分钟请填 00–59。"}
            </p>
          )}
          <div className="time-quick">
            <span className="time-quick-label">常用分钟</span>
            <div className="time-quick-grid">
              {QUICK_MINUTES.map((m) => (
                <button
                  type="button"
                  className="time-quick-btn"
                  key={m}
                  aria-pressed={minuteOk && pad(Number(minute)) === m}
                  aria-label={`${m} 分`}
                  onClick={() => setMinute(m)}
                >
                  {m}
                </button>
              ))}
            </div>
          </div>
          <div className="time-panel-actions">
            <button type="button" className="btn btn-primary" disabled={!candidate || exists} onClick={addCandidate}>
              {exists ? "已在列表" : replacing ? "更新时间" : "添加时间"}
            </button>
          </div>
        </div>
      )}
      </>}
      {!error && (!compact || !expanded) && (
        <div className="time-chips">
          {times.map((time) => (
            <span className="time-chip" key={time}>
              {compact ? <button type="button" className="create-edit-time" aria-label={"修改 " + time}
                onClick={() => { setEditing(true); pick(true, time); }}>{time}</button> : time}
              <button type="button" className="time-chip-x" aria-label={`删除 ${time}`}
                onClick={() => update(times.filter((t) => t !== time))}>
                <X size={13} aria-hidden="true" />
              </button>
            </span>
          ))}
          {!times.length && !required && <span className="empty-inline">未设置时点，不会自动执行。</span>}
          {compact && <button type="button" className="create-add-time" onClick={() => {
            setEditing(true);
            pick(true);
          }}><Plus size={15} />添加</button>}
        </div>
      )}
      {onCancel && (
        <div className="field-row">
          <button type="button" className="btn btn-primary" disabled={!!error || !times.length} onClick={() => onChange(times)}>应用时间</button>
          <button type="button" className="btn btn-ghost" onClick={onCancel}>撤销修改</button>
        </div>
      )}
    </div>
  );
}
