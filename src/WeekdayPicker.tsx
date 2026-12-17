import { useState } from "react";

/** 周一到周日：全站固定顺序，不再出现「日一…六」与「一二…日」混排 */
const ORDER = [1, 2, 3, 4, 5, 6, 0];
const LABELS = ["日", "一", "二", "三", "四", "五", "六"];

const same = (a: number[], b: number[]) =>
  a.length === b.length && [...a].sort((x, y) => x - y).every((d, i) => d === [...b].sort((x, y) => x - y)[i]);

const WORKDAYS = [1, 2, 3, 4, 5];
const WEEKEND = [0, 6];

/** 星期一为一周开始的统一文案：每天 / 工作日 / 周末 / 「周一、周三」 */
export function weekdayText(days: number[]): string {
  if (days.length === 7) return "每天";
  if (same(days, WORKDAYS)) return "工作日";
  if (same(days, WEEKEND)) return "周末";
  return ORDER.filter((d) => days.includes(d)).map((d) => `周${LABELS[d]}`).join("、");
}

interface Props {
  value: number[];
  onChange: (days: number[]) => void;
}

/** 重复星期选择：周一开头的顺序 + 每天/工作日/周末快捷档；取消最后一天时就地说明而不是 toast */
export default function WeekdayPicker({ value, onChange }: Props) {
  const [notice, setNotice] = useState("");

  function toggle(day: number) {
    if (value.includes(day)) {
      if (value.length === 1) {
        setNotice("至少要保留一天，否则不会自动执行");
        return;
      }
      setNotice("");
      onChange(value.filter((d) => d !== day));
      return;
    }
    setNotice("");
    onChange([...value, day].sort((a, b) => a - b));
  }

  function preset(days: number[]) {
    setNotice("");
    onChange(days);
  }

  return (
    <div className="week-picker">
      <div className="week-presets" role="group" aria-label="重复星期快捷设置">
        <button type="button" className="week-preset" aria-pressed={value.length === 7}
          onClick={() => preset([0, 1, 2, 3, 4, 5, 6])}>每天</button>
        <button type="button" className="week-preset" aria-pressed={same(value, WORKDAYS)}
          onClick={() => preset(WORKDAYS)}>工作日</button>
        <button type="button" className="week-preset" aria-pressed={same(value, WEEKEND)}
          onClick={() => preset(WEEKEND)}>周末</button>
      </div>
      <div className="week-row" role="group" aria-label="重复星期">
        {ORDER.map((day) => (
          <button
            key={day}
            type="button"
            className="week-pill"
            aria-label={`周${LABELS[day]}`}
            title={`周${LABELS[day]}`}
            aria-pressed={value.includes(day)}
            onClick={() => toggle(day)}
          >
            {LABELS[day]}
          </button>
        ))}
      </div>
      {notice && <p className="hint week-note" role="status">{notice}</p>}
    </div>
  );
}
