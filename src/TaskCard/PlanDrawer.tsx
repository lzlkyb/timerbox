import type { ReactNode } from "react";
import { X } from "lucide-react";
import BaseDialog from "../BaseDialog";

export default function PlanDrawer({ title, close, children }: {
  title: string;
  close: () => void;
  children: ReactNode;
}) {
  return (
    <BaseDialog className="plan-drawer" aria-label={title} onDismiss={close}>
      <div className="drawer-content">
        <div className="drawer-title">
          <h2>{title}</h2>
          <button type="button" className="icon-btn" onClick={close} aria-label="关闭"><X size={18} aria-hidden="true" /></button>
        </div>
        {children}
      </div>
    </BaseDialog>
  );
}
