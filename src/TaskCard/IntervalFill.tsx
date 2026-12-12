interface Props {
  hours: number;
  onHours: (h: number) => void;
  onFill: () => void;
}

/** 按固定间隔铺满 08:00–22:00，省得一个个时间手填。 */
export default function IntervalFill({ hours, onHours, onFill }: Props) {
  return (
    <div className="field">
      <span>按间隔快速填充</span>
      <div className="field-row">
        <select
          aria-label="快速填充的时间间隔"
          value={hours}
          onChange={(e) => onHours(Number(e.target.value))}
        >
          {[2, 3, 4, 6].map((h) => (
            <option key={h} value={h}>
              每 {h} 小时
            </option>
          ))}
        </select>
        <button className="btn btn-ghost" onClick={onFill}>
          填充 08:00–22:00
        </button>
      </div>
    </div>
  );
}
