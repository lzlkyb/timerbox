import { useEffect, useRef, useState } from "react";
import { JITTER_LIMIT } from "./normalize";

const PRESETS = [0, 5, 10, 15, 30];

interface Props {
  value: number;
  onChange: (value: number) => void;
  onBlur?: () => void;
}

/**
 * 随机延迟：常用档一点即选，非整档用数字框精确输入。
 * 与任务卡、新建弹窗共用同一套概念与文案（原「定时抖动 / 随机延迟上限」统一为「随机延迟」）。
 */
export default function RandomDelay({ value, onChange, onBlur }: Props) {
  const [raw, setRaw] = useState(String(value));
  const focused = useRef(false);
  const invalid = raw !== "" && (!/^\d+$/.test(raw) || Number(raw) < 0 || Number(raw) > JITTER_LIMIT);

  useEffect(() => {
    if (!focused.current && Number(raw) !== value) setRaw(String(value));
  }, [value]);

  function choose(next: number) {
    setRaw(String(next));
    onChange(next);
  }

  return (
    <div className="random-delay">
      <div className="preset-row" role="group" aria-label="随机延迟档位">
        {PRESETS.map((minutes) => (
          <button
            key={minutes}
            type="button"
            className="preset-btn"
            aria-pressed={value === minutes}
            onClick={() => choose(minutes)}
          >
            {minutes === 0 ? "准点" : `${minutes} 分钟`}
          </button>
        ))}
      </div>
      <label className="delay-custom">
        <span>自定义</span>
        <span className={"number-field" + (invalid ? " is-error" : "")}>
          <input
            type="text"
            inputMode="numeric"
            pattern="[0-9]*"
            aria-label="随机延迟自定义分钟"
            aria-invalid={invalid}
            value={raw}
            onFocus={() => { focused.current = true; }}
            onChange={(event) => {
              const cleaned = event.target.value.replace(/\D/g, "").slice(0, 2);
              setRaw(cleaned);
              if (cleaned !== "") {
                const n = Number(cleaned);
                if (n <= JITTER_LIMIT) onChange(n);
              }
            }}
            onBlur={() => {
              focused.current = false;
              if (raw === "") {
                setRaw(String(value));
                onBlur?.();
                return;
              }
              if (invalid) return;
              const canonical = String(Number(raw));
              if (canonical !== raw) setRaw(canonical);
              onChange(Number(raw));
              onBlur?.();
            }}
          />
          <span className="number-unit" aria-hidden="true">分钟</span>
        </span>
      </label>
      {invalid && (
        <p className="field-error" role="alert">范围 0–{JITTER_LIMIT} 分钟，0 为准点</p>
      )}
      <p className="hint">0 表示准点执行；大于 0 时会在设定时间后随机延迟不超过该分钟数。</p>
    </div>
  );
}
