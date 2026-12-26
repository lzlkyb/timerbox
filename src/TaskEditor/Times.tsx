import { Plus, X, Clock3 } from "lucide-react";
import { parseTimes } from "../timeEditor";
import { animateUI, motionAllowed } from "../motion";
import { useId, useLayoutEffect, useRef, useState } from "react";
const pad = (n: number) => String(n).padStart(2, "0");
// 单格编辑允许暂时清空小时或分钟，批量草稿中的其他分隔符不能拆成输入框。
const chipText = /^\d{0,2}:\d{0,2}( \d{0,2}:\d{0,2})*$/;
export default function Times({
  value,
  onChange,
  onInput,
}: {
  value: string;
  onChange: (times: string[]) => void;
  onInput: (text: string) => void;
}) {
  const [batch, setBatch] = useState(() => !chipText.test(value));
  const [notice, setNotice] = useState("");
  const toggle = useRef<HTMLButtonElement>(null);
  const row = useRef<HTMLDivElement>(null);
  const positions = useRef<Map<string, DOMRect> | null>(null);
  const restoreFocus = useRef<HTMLElement | null>(null);
  const messageId = useId();
  const times = !batch && chipText.test(value) ? value.split(" ") : [];
  const parsed = parseTimes(value);
  const problem = parsed.error || (!parsed.times.length ? "请至少设置一个执行时间。" : "");

  // 保持输入框按位置复用，不在逐字编辑时重挂。只在增删前按时点记录位置，包含末尾的添加按钮。
  function remember(removed?: number) {
    if (!row.current || !motionAllowed()) return;
    const before = new Map<string, DOMRect>();
    Array.from(row.current.children).forEach((child, i) => {
      if (i === removed) return;
      const time = times[i]?.padStart(5, "0") ?? "add";
      if (!before.has(time)) before.set(time, child.getBoundingClientRect());
    });
    positions.current = before;
  }

  useLayoutEffect(() => {
    restoreFocus.current?.focus();
    restoreFocus.current = null;
    const before = positions.current;
    positions.current = null;
    if (!before || !row.current) return;
    const bounds = row.current.getBoundingClientRect();
    const moves = Array.from(row.current.children, (el, i) => ({
      el, from: before.get(times[i]?.padStart(5, "0") ?? "add"), to: el.getBoundingClientRect(),
    }));
    for (const { el, from, to } of moves) {
      if (to.bottom < bounds.top || to.top > bounds.bottom) continue;
      if (!from) {
        animateUI(el, [{ opacity: .3, scale: .94, backgroundColor: "var(--accent-soft)" }, {}]);
      } else if (from.top !== to.top || from.left !== to.left) {
        // 限制在时点间隙内，跨午夜插入或换行时不扫过相邻输入框。
        const dx = from.top === to.top ? Math.sign(from.left - to.left) * 4 : 0;
        const dy = Math.sign(from.top - to.top) * 4;
        animateUI(el, [{ translate: dx + "px " + dy + "px", opacity: .65 }, { translate: "0 0", opacity: 1 }]);
      }
    }
  }, [batch, value]);

  function finish() {
    // Esc 只收起这一层。非法或未写完的文本仍由父表单持有，不能用空数组覆盖。
    if (!problem) onChange(parsed.times);
    restoreFocus.current = toggle.current;
    setBatch(false);
  }

  function remove(index: number, button: HTMLButtonElement) {
    remember(index);
    setNotice("");
    const next = times.filter((_, i) => i !== index);
    if (!next.length) {
      setBatch(true);
    } else {
      // 时点按索引复用节点，优先落到原位，删除末项则回到前一项。
      const chip = button.closest(".ed-time");
      const target = index < next.length ? chip : chip?.previousElementSibling;
      restoreFocus.current = target?.querySelector("input") ?? null;
    }
    onInput(next.join(" "));
  }

  function replaceTime(index: number, time: string) {
    setNotice("");
    const next = [...times];
    next[index] = time;
    onInput(next.join(" "));
  }

  function update(index: number, part: number, value: string) {
    const bits = times[index].split(":");
    bits[part] = value;
    replaceTime(index, bits.join(":"));
  }
  function paste(index: number, part: number, text: string) {
    let time: string;
    if (/^\d{1,2}$/.test(text) && Number(text) < (part ? 60 : 24)) {
      const bits = times[index].split(":");
      bits[part] = pad(Number(text));
      time = bits.join(":");
    } else {
      const incoming = parseTimes(text);
      if (incoming.times.length > 1 || incoming.duplicates) {
        setNotice("要粘贴多个时点，请使用批量编辑。原时点已保留。");
        return;
      }
      if (!incoming.times.length) {
        setNotice("时间无效，请用 24 小时制，如 08:30。原时点已保留。");
        return;
      }
      time = incoming.times[0];
    }
    if (times.some((other, i) => i !== index && other === time)) {
      setNotice(time + " 已存在，原时点已保留。");
      return;
    }
    replaceTime(index, time);
  }
  function add() {
    setNotice("");
    const [hour, minute] = (times[times.length - 1] || "06:00").split(":").map(Number);
    for (let i = 0; i < 1440; i++) {
      const at = (hour * 60 + minute + 180 + i) % 1440;
      const value = pad(Math.floor(at / 60)) + ":" + pad(at % 60);
      if (!parsed.times.includes(value)) {
        // 添加会直接写入排期，沿用预览已标准化、去重的时点。
        remember();
        onChange([...parsed.times, value].sort());
        return;
      }
    }
  }

  return (
    <section
      className="create-time"
      data-time-batch={batch || undefined}
      onKeyDown={(e) => {
        if (!batch || e.key !== "Escape") return;
        e.stopPropagation();
        if (e.defaultPrevented || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
        e.preventDefault();
        finish();
      }}
    >
      <h4>
        <Clock3 />
        执行时间
        <button
          type="button"
          ref={toggle}
          className="ed-link push"
          aria-expanded={batch}
          disabled={batch && !!problem}
          onClick={() => {
            setNotice("");
            if (batch) finish();
            else setBatch(true);
          }}
        >
          {batch ? "完成编辑" : "批量编辑"}
        </button>
      </h4>
      {batch ? (
        <textarea
          className="ed-input"
          autoFocus
          aria-label="执行时间"
          aria-invalid={!!problem}
          aria-describedby={messageId}
          placeholder="如 08:30 12:00 21:30"
          value={value}
          onChange={(e) => onInput(e.target.value)}
        />
      ) : times.length > 0 && (
        <div className="ed-times" ref={row}>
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
                      aria-describedby={messageId}
                      aria-invalid={!bit || Number(bit) >= max || (j === 1 && bit.length < 2)}
                      maxLength={2}
                      value={bit}
                      onPaste={(e) => {
                        e.preventDefault();
                        paste(i, j, e.clipboardData.getData("text").trim());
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
                        } else {
                          setNotice(j ? "分钟请输入 00 到 59。" : "小时请输入 00 到 23。");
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
                onClick={(e) => remove(i, e.currentTarget)}
              >
                <X size={13} />
              </button>
            </div>
          ))}
          <button type="button" className="ed-add" disabled={!!parsed.error || parsed.times.length === 1440} onClick={add}>
            <Plus size={14} />
            添加
          </button>
        </div>
      )}
      <div id={messageId}>
        {(notice || problem) && <small className="ed-warn" role="alert">
          {notice || problem}{!batch && !times.length && " 请打开批量编辑继续填写。"}
        </small>}
        {!notice && !!parsed.duplicates && <small role="status">将合并 {parsed.duplicates} 个重复时点</small>}
      </div>
    </section>
  );
}
