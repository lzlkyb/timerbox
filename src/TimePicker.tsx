import { useId, useState } from "react";
import { Plus, X } from "lucide-react";
import { parseTimes } from "./timeEditor";
import "./TimePicker.css";

const pad = (n: number) => String(n).padStart(2, "0");
const HOURS = Array.from({ length: 24 }, (_, i) => pad(i));
const MINUTES = Array.from({ length: 60 }, (_, i) => pad(i));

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
}

export function TimeEditor({ value, onInput, onChange, onCancel, required }: EditorProps) {
  const [hour, setHour] = useState("08");
  const [minute, setMinute] = useState("30");
  const [picking, setPicking] = useState(false);
  const hint = useId();
  const { times, error, duplicates } = parseTimes(value);
  const problem = error || (required && !times.length ? "请至少设置一个执行时点。" : "");
  const candidate = hour + ":" + minute;
  const exists = times.includes(candidate);

  function update(next: string[]) {
    if (onCancel) onInput(next.join(" "));
    else onChange(next);
  }

  return (
    <div className="time-picker time-editor">
      <div className="time-input-row">
        <textarea
          rows={1}
          aria-label="执行时点"
          aria-describedby={hint}
          aria-invalid={!!problem}
          placeholder="08:30 12:39 22:49"
          spellCheck={false}
          value={value}
          onChange={(event) => onInput(event.target.value)}
        />
        <button type="button" className="btn btn-ghost" aria-expanded={picking} onClick={() => setPicking(!picking)}>
          <Plus size={15} aria-hidden="true" />逐个添加
        </button>
      </div>
      <p className="hint" id={hint} role={problem ? "alert" : undefined}>
        {problem || <>可粘贴多个时间，用空格、逗号或换行分隔。{!!duplicates && `已合并 ${duplicates} 个重复时点。`}</>}
      </p>
      {picking && (
        <div className="time-add-row">
          <select className="time-select" value={hour} onChange={(e) => setHour(e.target.value)} aria-label="选择小时">
            {HOURS.map((h) => <option key={h}>{h}</option>)}
          </select>
          <span className="time-colon">:</span>
          <select className="time-select" value={minute} onChange={(e) => setMinute(e.target.value)} aria-label="选择分钟">
            {MINUTES.map((m) => <option key={m}>{m}</option>)}
          </select>
          <button type="button" className="btn btn-ghost" disabled={!!error || exists}
            onClick={() => update([...times, candidate].sort())}>
            {exists ? "已在列表" : "添加时间"}
          </button>
        </div>
      )}
      {!error && (
        <div className="time-chips">
          {times.map((time) => (
            <span className="time-chip" key={time}>
              {time}
              <button type="button" className="time-chip-x" aria-label={`删除 ${time}`}
                onClick={() => update(times.filter((t) => t !== time))}>
                <X size={13} aria-hidden="true" />
              </button>
            </span>
          ))}
          {!times.length && !required && <span className="empty-inline">未设置时点，不会自动执行。</span>}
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
