import { useEffect, useRef, useState, type InputHTMLAttributes } from "react";

interface Props extends Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange" | "type"> {
  value: number;
  onChange: (value: number) => void;
  min?: number;
  max?: number;
  unit: string;
  /** 无障碍名称 */
  label: string;
  /** 范围提示的辅助说明 id */
  describedBy?: string;
  unitId?: string;
}

/**
 * 非负整数输入：统一数字键盘、单位后缀与越界就地提示。
 * 输入过程中保留原始字符（允许暂时为空），失焦时合法值规范化，越界值保留红框提示。
 */
export default function NumberField({
  value,
  onChange,
  min = 0,
  max = Number.MAX_SAFE_INTEGER,
  unit,
  label,
  describedBy,
  unitId,
  className = "",
  onBlur,
  onFocus,
  ...input
}: Props) {
  const [raw, setRaw] = useState(String(value));
  const focused = useRef(false);
  const number = Number(raw);
  const invalid = raw !== "" && (number < min || number > max);

  useEffect(() => {
    if (focused.current) return;
    if (raw !== "" && Number(raw) === value) return;
    setRaw(String(value));
  }, [value]);

  return (
    <span className={"number-field" + (invalid ? " is-error" : "") + (className ? " " + className : "")}>
      <input
        {...input}
        type="text"
        inputMode="numeric"
        pattern="[0-9]*"
        aria-label={label}
        aria-describedby={describedBy}
        aria-invalid={invalid}
        value={raw}
        onFocus={(event) => {
          focused.current = true;
          onFocus?.(event);
        }}
        onChange={(event) => {
          const cleaned = event.target.value.replace(/\D/g, "");
          setRaw(cleaned);
          if (cleaned !== "") onChange(Number(cleaned));
        }}
        onBlur={(event) => {
          focused.current = false;
          if (raw === "") {
            setRaw(String(value));
            onBlur?.(event);
            return;
          }
          if (invalid) {
            // 越界时不提交，保留输入让用户看到红框与范围提示
            return;
          }
          const canonical = String(Number(raw));
          if (canonical !== raw) setRaw(canonical);
          onChange(Number(raw));
          onBlur?.(event);
        }}
      />
      <span className="number-unit" id={unitId} aria-hidden="true">{unit}</span>
      {invalid && (
        <span className="field-error" role="alert">
          范围 {min}–{max} {unit}
        </span>
      )}
    </span>
  );
}
