import { Plus, X, Clock3 } from "lucide-react";
import { parseTimes } from "../timeEditor";
import { useState } from "react";
const pad = (n: number) => String(n).padStart(2, "0");
export default function Times({
  value,
  onChange,
  onInput,
}: {
  value: string;
  onChange: (times: string[]) => void;
  onInput: (text: string) => void;
}) {
  const [batch, setBatch] = useState(false);
  const times = value.trim() ? value.split(" ") : [];
  const parsed = parseTimes(value);

  function update(index: number, part: number, value: string) {
    const next = [...times];
    const bits = next[index].split(":");
    bits[part] = value;
    next[index] = bits.join(":");
    onInput(next.join(" "));
  }
  function add() {
    const [hour, minute] = (times[times.length - 1] || "06:00").split(":").map(Number);
    for (let i = 0; i < 1440; i++) {
      const at = (hour * 60 + minute + 180 + i) % 1440;
      const value = pad(Math.floor(at / 60)) + ":" + pad(at % 60);
      if (!times.includes(value)) {
        onChange([...times, value].sort());
        return;
      }
    }
  }

  return (
    <section className="create-time">
      <h4>
        <Clock3 />
        执行时间
        <button
          type="button"
          className="ed-link push"
          disabled={batch && (!parsed.times.length || !!parsed.error)}
          onClick={() => {
            if (batch) onChange(parsed.times);
            setBatch(!batch);
          }}
        >
          {batch ? "完成编辑" : "批量编辑"}
        </button>
      </h4>
      {batch || !times.length || value.includes(",") || value.includes("\n") ? (
        <>
          <textarea
            className="ed-input"
            autoFocus
            aria-label="执行时间"
            placeholder="如 08:30 12:00 21:30"
            value={value}
            onChange={(e) => {
              setBatch(true);
              onInput(e.target.value);
            }}
          />
          {parsed.error && <small className="ed-warn">{parsed.error}</small>}
          {!!parsed.duplicates && <small>已合并 {parsed.duplicates} 个重复时点</small>}
        </>
      ) : (
        <div className="ed-times">
          {times.map((t, i) => (
            <div className="ed-time time-chip" key={i}>
              {t.split(":").map((bit, j) => {
                const max = j ? 60 : 24;
                const adjust = (n: number) => update(i, j, pad((Number(bit) + n + max) % max));
                return (
                  <span key={j}>
                    {j ? ":" : ""}
                    <input
                      aria-label={"时点 " + (i + 1) + (j ? " 分钟" : " 小时")}
                      inputMode="numeric"
                      maxLength={2}
                      value={bit}
                      onPaste={(e) => {
                        const text = e.clipboardData.getData("text");
                        if (text.includes(":") || text.includes("：")) {
                          e.preventDefault();
                          setBatch(true);
                          onInput(text);
                        }
                      }}
                      onFocus={(e) => e.currentTarget.select()}
                      onClick={(e) => e.currentTarget.select()}
                      onKeyDown={(e) => {
                        if (["ArrowDown", "ArrowUp"].includes(e.key)) {
                          e.preventDefault();
                          adjust(e.key === "ArrowDown" ? -1 : 1);
                        }
                      }}
                      onChange={(e) => {
                        const n = e.target.value;
                        if (/^\d{0,2}$/.test(n) && Number(n) < max) {
                          update(i, j, n);
                          if (!j && n.length === 2) e.target.parentElement?.nextElementSibling?.querySelector("input")?.focus();
                        }
                      }}
                      onBlur={(e) => {
                        if (e.target.value.length === 1) update(i, j, pad(Number(e.target.value)));
                      }}
                    />
                  </span>
                );
              })}
              <button
                type="button"
                className="time-chip-x"
                aria-label={"删除 " + t}
                onClick={() => onChange(times.filter((_, n) => n !== i))}
              >
                <X size={13} />
              </button>
            </div>
          ))}
          <button type="button" className="ed-add" disabled={!!parsed.error} onClick={add}>
            <Plus size={14} />
            添加
          </button>
        </div>
      )}
      {!batch && parsed.error && <small className="ed-warn">请补全时点，或移除不需要的时间。</small>}
      {!batch && !!parsed.duplicates && <small>保存时会合并重复时点</small>}
    </section>
  );
}
