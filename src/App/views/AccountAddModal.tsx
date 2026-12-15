import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { useModalFocus } from "../../useModalFocus";

interface Props {
  user: string;
  password: string;
  onUser: (value: string) => void;
  onPassword: (value: string) => void;
  /** 提交保存；成功后由调用方关闭弹窗，失败时留在弹窗内重试 */
  onAdd: () => Promise<void> | void;
  onClose: () => void;
}

/** 添加 Zepp Life 账号：字段少，放进小弹窗，不再占用账号列表顶部 */
export default function AccountAddModal({
  user,
  password,
  onUser,
  onPassword,
  onAdd,
  onClose,
}: Props) {
  const [busy, setBusy] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  // ESC 关闭（保存中不可关）、Tab 圈在弹窗内、关闭后焦点还给触发按钮
  useModalFocus(cardRef, onClose, busy, true);

  async function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    try {
      await onAdd();
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  return (
    <div className="modal-overlay" onClick={() => !busy && onClose()}>
      <div
        className="modal-card modal-card-sm"
        ref={cardRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="account-add-title"
        tabIndex={-1}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-head">
          <h2 id="account-add-title">添加账号</h2>
          {!busy && (
            <button type="button" className="icon-btn" onClick={onClose} title="关闭" aria-label="关闭">
              <X size={18} aria-hidden="true" />
            </button>
          )}
        </div>
        <form className="modal-body account-add-form" onSubmit={(event) => void submit(event)}>
          <label className="field">
            <span>邮箱或手机号</span>
            <input
              autoComplete="username"
              value={user}
              disabled={busy}
              onChange={(event) => onUser(event.target.value)}
            />
          </label>
          <label className="field">
            <span>Zepp Life 密码</span>
            <input
              type="password"
              autoComplete="new-password"
              value={password}
              disabled={busy}
              onChange={(event) => onPassword(event.target.value)}
            />
          </label>
          <div className="modal-actions">
            <button type="button" className="btn btn-ghost" onClick={onClose} disabled={busy}>
              取消
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy}>
              {busy ? "保存中…" : "保存账号"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
