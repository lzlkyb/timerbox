import { useState } from "react";
import { Plus, X } from "lucide-react";

/**
 * 时间点选择控件：下拉选时/分，点「添加」入列；已选的点显示为可删除的标签。
 *
 * 为什么不用文本输入框：手输 "08:30, 12:39" 这种串，少个冒号、写个 "8:30"、
 * 用中文逗号、多打个空格，都会变成保存报错或静默丢点。下拉选择从结构上
 * 就不可能产生非法值，用户也不需要记住格式。
 */

const HOURS = Array.from({ length: 24 }, (_, i) => i);
// 分钟给满 60 个：历史配置里存在 12:39、22:49 这类非 5 倍数的点，
// 只给 0/5/10 会导致这些值显示不出来、也再选不回来
const MINUTES = Array.from({ length: 60 }, (_, i) => i);

const pad = (n: number) => String(n).padStart(2, "0");
const fmt = (h: number, m: number) => `${pad(h)}:${pad(m)}`;

interface Props {
  times: string[];
  onChange: (times: string[]) => void;
  onNotify: (msg: string) => void;
}

export default function TimePicker({ times, onChange, onNotify }: Props) {
  /** 当前待添加的时/分，默认取一个常见值，避免一进来是 00:00 */
  const [hour, setHour] = useState(8);
  const [minute, setMinute] = useState(30);

  const candidate = fmt(hour, minute);
  const exists = times.includes(candidate);

  function add() {
    if (exists) {
      onNotify(`${candidate} 已经在列表里了`);
      return;
    }
    onChange([...times, candidate].sort());
  }

  function remove(t: string) {
    onChange(times.filter((x) => x !== t));
  }

  return (
    <div className="time-picker">
      <div className="time-add-row">
        <select
          className="time-select"
          value={hour}
          onChange={(e) => setHour(Number(e.target.value))}
          title="小时"
          aria-label="选择小时"
        >
          {HOURS.map((h) => (
            <option key={h} value={h}>
              {pad(h)}
            </option>
          ))}
        </select>
        <span className="time-colon">:</span>
        <select
          className="time-select"
          value={minute}
          onChange={(e) => setMinute(Number(e.target.value))}
          title="分钟"
          aria-label="选择分钟"
        >
          {MINUTES.map((m) => (
            <option key={m} value={m}>
              {pad(m)}
            </option>
          ))}
        </select>
        <button
          className="btn btn-ghost"
          onClick={add}
          disabled={exists}
          title={exists ? "这个时间点已经在列表里" : "添加到执行时间列表"}
        >
          {!exists && <Plus size={14} aria-hidden="true" />}
          {exists ? "已在列表" : "添加时间"}
        </button>
      </div>

      <div className="time-chips">
        {times.length === 0 && (
          <span className="empty-inline">
            还没有时间点。选好时/分后点「添加」，否则不会自动执行。
          </span>
        )}
        {times.map((t) => (
          <span className="time-chip" key={t}>
            {t}
            <button
              className="time-chip-x"
              title={`删除 ${t}`}
              aria-label={`删除 ${t}`}
              onClick={() => remove(t)}
            >
              <X size={13} aria-hidden="true" />
            </button>
          </span>
        ))}
      </div>

      {times.length > 0 && (
        <p className="hint">
          共 {times.length} 个时间点，按本机时间执行。
        </p>
      )}
    </div>
  );
}