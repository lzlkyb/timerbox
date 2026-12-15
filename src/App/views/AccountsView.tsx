import { Info, Plus, Trash2, UserRound, UsersRound } from "lucide-react";
import { maskUser, type Account } from "../../api";
import AccountAddModal from "./AccountAddModal";

interface Props {
  active: boolean;
  accounts: Account[];
  showAdd: boolean;
  onOpenAdd: () => void;
  onCloseAdd: () => void;
  draftUser: string;
  draftPassword: string;
  onDraftUser: (value: string) => void;
  onDraftPassword: (value: string) => void;
  onAdd: () => Promise<void> | void;
  onUpdate: (user: string, patch: Partial<Account>) => void;
  onSavePassword: (user: string) => void;
  onToggle: (user: string, enabled: boolean) => void;
  onRemove: (user: string) => void;
  /** 移除已进入待确认态的账号：按钮要显式变成「确认移除」 */
  confirmRemove: string | null;
}

/** 账号：密码单向下行（读回来的永远是空串，输入新值才提交） */
export default function AccountsView({
  active,
  accounts,
  showAdd,
  onOpenAdd,
  onCloseAdd,
  draftUser,
  draftPassword,
  onDraftUser,
  onDraftPassword,
  onAdd,
  onUpdate,
  onSavePassword,
  onToggle,
  onRemove,
  confirmRemove,
}: Props) {
  return (
    <>
      <section id="view-accounts" hidden={!active} aria-labelledby="accounts-heading">
        <div className="page-head">
          <h1 id="accounts-heading">账号</h1>
          <button className="btn btn-primary" aria-haspopup="dialog" onClick={onOpenAdd}>
            <Plus size={16} aria-hidden="true" />
            添加账号
          </button>
        </div>

        <div className="panel account-list">
          {accounts.length === 0 && !showAdd && (
            <div className="empty">
              <UsersRound size={24} aria-hidden="true" />
              <strong>还没有账号</strong>
              <span>添加 Zepp Life 账号后即可执行刷步任务。</span>
              <button className="btn btn-primary btn-sm" onClick={onOpenAdd}>
                <Plus size={14} aria-hidden="true" />添加账号
              </button>
            </div>
          )}
          {accounts.map((account) => {
            const name = maskUser(account.user);
            return (
              <div className="account" key={account.user}>
                <div className="account-identity">
                  <UserRound size={18} aria-hidden="true" />
                  <strong>{name}</strong>
                </div>
                <input
                  className="inline-pwd"
                  type="password"
                  value={account.password}
                  placeholder="密码已保存"
                  aria-label={`修改 ${name} 的密码`}
                  title="输入新密码后离开此字段即可保存"
                  onChange={(event) => onUpdate(account.user, { password: event.target.value })}
                  onBlur={() => onSavePassword(account.user)}
                />
                <div className="account-controls">
                  <label className="switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label={`启用账号 ${name}`}
                      checked={account.enabled}
                      onChange={(event) => onToggle(account.user, event.target.checked)}
                    />
                    <span className="track" />
                  </label>
                  {confirmRemove === account.user ? (
                    <button
                      className="btn btn-danger btn-sm"
                      title="确认移除账号"
                      aria-label={`确认移除账号 ${name}`}
                      onClick={() => onRemove(account.user)}
                    >
                      确认移除
                    </button>
                  ) : (
                    <button
                      className="icon-btn icon-danger"
                      aria-label={`移除账号 ${name}`}
                      title="移除账号"
                      onClick={() => onRemove(account.user)}
                    >
                      <Trash2 size={16} aria-hidden="true" />
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
        <p className="info-line">
          <Info size={16} aria-hidden="true" />
          <span>在 Zepp Life 中绑定微信或支付宝后，步数才能同步到运动页。移除账号会同时清除其登录缓存。</span>
        </p>
      </section>

      {showAdd && (
        <AccountAddModal
          user={draftUser}
          password={draftPassword}
          onUser={onDraftUser}
          onPassword={onDraftPassword}
          onAdd={onAdd}
          onClose={onCloseAdd}
        />
      )}
    </>
  );
}
