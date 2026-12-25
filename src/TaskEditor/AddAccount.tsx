import { useState } from "react";
import { api } from "../api";

interface Props {
  busy: boolean;
  setBusy: (value: boolean) => void;
  onAdded: (id: string) => Promise<void>;
}
export default function AddAccount({ busy, setBusy, onAdded }: Props) {
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  async function save() {
    if (busy || !user.trim() || !password) return;
    setBusy(true);
    setError("");
    try {
      await api.addAccount(user.trim(), password);
      setPassword("");
      const account = (await api.getConfig()).accounts.find((a) => a.user === user.trim());
      if (!account) throw new Error("账号已保存，请刷新账号列表");
      await onAdded(account.id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div
      className="create-rules"
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          void save();
        }
      }}
    >
      <label className="field">
        Zepp Life 账号
        <input name="login" autoComplete="username" value={user} onChange={(e) => setUser(e.target.value)} />
      </label>
      <label className="field">
        密码
        <input
          name="password"
          type="password"
          autoComplete="current-password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
      </label>
      {error && (
        <p role="alert" className="ed-warn">
          {error}
        </p>
      )}
      <button type="button" className="btn btn-primary" disabled={busy || !user.trim() || !password} onClick={() => void save()}>
        保存并选用账号
      </button>
    </div>
  );
}
