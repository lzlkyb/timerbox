import type { ReactNode } from "react";
import { X } from "lucide-react";
import BaseDialog, { useDialogExit } from "../BaseDialog";

export default function PlanDrawer({ title, close, children }: {
  title: string;
  close: () => void;
  children: ReactNode;
}) {
  const { content, dismiss } = useDialogExit(close);
  return (
    <BaseDialog className="plan-drawer" aria-label={title} onDismiss={dismiss}>
      <div className="drawer-content" ref={content}>
        <div className="drawer-title">
          <h2>{title}</h2>
          <button type="button" className="icon-btn" onClick={dismiss} aria-label="关闭"><X size={18} aria-hidden="true" /></button>
        </div>
        {children}
      </div>
    </BaseDialog>
  );
}
