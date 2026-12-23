import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { History, X } from "lucide-react";

export interface ReceiptControl {
  selected: boolean;
  dock: HTMLElement | null;
  toggle: () => void;
}

export default function Receipt({ control, title, subtitle, children, onDetails }: {
  control: ReceiptControl;
  title: string;
  subtitle: string;
  children: ReactNode;
  onDetails: () => void;
}) {
  const [wide, setWide] = useState(false);
  const panel = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    // 侧栏开合也会改变任务列表可用宽度，不能只根据窗口判断。
    const area = control.dock?.parentElement;
    if (!area || typeof ResizeObserver === "undefined") return;
    const measure = () => setWide(area.clientWidth >= 1016);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(area);
    return () => observer.disconnect();
  }, [control.dock]);
  useLayoutEffect(() => {
    if (!wide) panel.current?.scrollIntoView?.({ block: "nearest" });
  }, [wide]);

  const content = <aside ref={panel} className="task-receipt" aria-label={title + "的执行回执"}>
    <div className="receipt-heading"><History size={15} aria-hidden="true" />执行回执
      <button className="icon-btn" aria-label="收起回执" onClick={() => {
        document.querySelector<HTMLButtonElement>('.task-result[aria-expanded="true"]')?.focus({ preventScroll: true });
        control.toggle();
      }}><X size={16} aria-hidden="true" /></button>
    </div>
    <h2>{title}</h2><p className="hint">{subtitle}</p>
    {children}
    <button className="btn btn-ghost btn-sm" onClick={onDetails}>查看任务详情</button>
  </aside>;
  // 回执沿用任务卡对账号和执行状态的判断，两种布局只挂载一份内容。
  return wide && control.dock ? createPortal(content, control.dock) : content;
}
