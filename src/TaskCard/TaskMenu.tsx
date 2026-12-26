import { useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Copy, Ellipsis, Pause, Pencil, Play, Trash2 } from "lucide-react";
import { useTwoStep } from "../useTwoStep";
import "./taskMenu.css";

interface Props {
  name: string;
  enabled: boolean;
  blocked: boolean;
  removeArmed: boolean;
  onEdit: () => void;
  onToggle: () => void;
  onCopy?: () => void;
  onRemove: () => void;
}

// 父级的确认在菜单收起后仍可能有效。每次打开任一菜单，都要重新明确选择删除。
export function DeleteTaskButton({ blocked, removeArmed, onRemove, close }: Pick<Props, "blocked" | "removeArmed" | "onRemove"> & {
  close?: () => void;
}) {
  const [armed, tap, reset] = useTwoStep<boolean>();
  useLayoutEffect(() => {
    if (!removeArmed) reset();
  }, [removeArmed, reset]);
  const confirm = armed && removeArmed;
  function remove() {
    const step = tap(true);
    if (!removeArmed) onRemove();
    else if (step === "confirm") {
      close?.();
      onRemove();
    }
  }
  return <button type="button" disabled={blocked} className={close ? "task-menu-delete" : "ed-danger"}
    role={close ? "menuitem" : undefined} tabIndex={close ? -1 : undefined}
    title={confirm ? "确认删除任务" : "删除任务"} onClick={remove}>
    <Trash2 /><span aria-live="polite">{confirm ? "确认删除" : "删除任务"}</span>
  </button>;
}

export default function TaskMenu({ name, enabled, blocked, removeArmed, onEdit, onToggle, onCopy, onRemove }: Props) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [start, setStart] = useState<"first" | "last" | null>(null);

  function close(restore = true) {
    setStart(null);
    if (restore) trigger.current?.focus({ preventScroll: true });
  }

  function items() {
    return Array.from(panel.current!.querySelectorAll<HTMLButtonElement>("button:enabled"));
  }

  useLayoutEffect(() => {
    if (!start) return;
    const button = trigger.current!;
    const menu = panel.current!;
    const rect = button.getBoundingClientRect();
    const { offsetWidth: width, offsetHeight: height } = menu;
    const below = rect.bottom + 5;
    const top = below + height <= window.innerHeight - 8 ? below : rect.top - 5 - height;
    menu.style.left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8)) + "px";
    menu.style.top = Math.max(8, top) + "px";
    const list = items();
    list[start === "last" ? list.length - 1 : 0].focus({ preventScroll: true });

    function outside(event: Event) {
      const node = event.target as Node;
      if (!button.contains(node) && !menu.contains(node)) close(false);
    }
    // 菜单挂在 body 上避开列表裁切。列表滚动后立即收起，避免指向另一行。
    function moved(event: Event) {
      if (event.target !== menu) close();
    }
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside, true);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", moved);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside, true);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", moved);
    };
  }, [start]);

  function navigate(event: React.KeyboardEvent) {
    const { key } = event;
    if (key === "Tab") {
      // 让浏览器从行尾按钮继续原来的 Tab 顺序。
      close();
      return;
    }
    if (event.repeat && (key === "Enter" || key === " ")) event.preventDefault();
    if (!["Escape", "ArrowDown", "ArrowUp", "Home", "End"].includes(key)) return;
    event.preventDefault();
    event.stopPropagation();
    if (key === "Escape") return close();
    const list = items();
    const index = list.indexOf(document.activeElement as HTMLButtonElement);
    const next = key === "Home" ? 0 : key === "End" ? list.length - 1
      : (index + (key === "ArrowDown" ? 1 : -1) + list.length) % list.length;
    list[next].focus();
  }

  return <>
    <button type="button" className="icon-btn task-menu-trigger" title="更多操作" aria-label={"更多操作 " + name}
      aria-haspopup="menu" aria-expanded={!!start} aria-controls={start ? id : undefined}
      ref={trigger} onClick={() => start ? close() : setStart("first")}
      onKeyDown={event => {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          setStart(event.key === "ArrowDown" ? "first" : "last");
        }
      }}>
      <Ellipsis size={18} aria-hidden="true" />
    </button>
    {start && createPortal(
      <div id={id} className="task-row-menu" role="menu" aria-label={name + "的操作"} ref={panel} onKeyDown={navigate}>
        <button type="button" role="menuitem" tabIndex={-1} onClick={() => { close(); onEdit(); }}>
          <Pencil />编辑任务
        </button>
        <button type="button" role="menuitem" tabIndex={-1} disabled={blocked} onClick={() => { close(); onToggle(); }}>
          {enabled ? <Pause /> : <Play />}{enabled ? "暂停任务" : "启用任务"}
        </button>
        {onCopy && <button type="button" role="menuitem" tabIndex={-1} disabled={blocked} onClick={() => { close(); onCopy(); }}>
          <Copy />复制任务
        </button>}
        <DeleteTaskButton blocked={blocked} removeArmed={removeArmed} onRemove={onRemove} close={close} />
      </div>, document.body,
    )}
  </>;
}
