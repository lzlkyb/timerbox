import BaseDialog, { useDialogExit } from "./BaseDialog";

interface Props {
  title: string;
  confirmLabel: string;
  busy?: boolean;
  onCancel: () => void;
  onConfirm: () => void;
  children: React.ReactNode;
}

/** 破坏性操作的确认弹窗：把后果逐条说清楚，再让人决定 */
export default function ConfirmDialog({
  title,
  confirmLabel,
  busy = false,
  onCancel,
  onConfirm,
  children,
}: Props) {
  const { content, dismiss } = useDialogExit(onCancel);
  return (
    <BaseDialog
      className="location-dialog confirm-dialog"
      aria-label={title}
      onDismiss={dismiss}
      blocked={busy}
    >
      <div className="panel cloud-login-card" ref={content}>
        <h2>{title}</h2>
        {children}
        <div className="cloud-access-actions">
          <button className="btn btn-ghost" type="button" onClick={dismiss} disabled={busy}>
            取消
          </button>
          <button className="btn btn-danger" type="button" onClick={onConfirm} disabled={busy}>
            {busy ? "处理中…" : confirmLabel}
          </button>
        </div>
      </div>
    </BaseDialog>
  );
}
