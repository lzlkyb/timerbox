import "./secondary.css";
import { useRef, useState, type FormEvent } from "react";
import { Cloud, ShieldCheck } from "lucide-react";
import CloudInsecureNotice from "../CloudInsecureNotice";
import type { CloudCtl } from "../useCloud";

interface Props {
  cloud: CloudCtl;
  expired?: boolean;
  purpose?: string;
  onConnected: () => void | Promise<void>;
  onCancel?: () => void;
}

/** 任务卡与云端中心共用表单，关闭时卸载，避免下次打开还带着上一次的输入。 */
export default function CloudAccess({ cloud, expired, purpose, onConnected, onCancel }: Props) {
  const submitting = useRef(false);
  const passwordField = useRef<HTMLInputElement>(null);
  const [email, setEmail] = useState(cloud.cloud?.account_email || cloud.cloud?.email || "");
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const login = !cloud.cloud?.logged_in || expired;
  const server = cloud.cloud?.origin || (!cloud.cloud?.default_is_placeholder && cloud.cloud?.default_origin);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (submitting.current || cloud.busy || (login && (!email.trim() || !password))) return;
    submitting.current = true;
    setError("");
    try {
      let state = login ? await cloud.login(email.trim(), password) : await cloud.connectDevice();
      if (login && !state.paired) state = await cloud.connectDevice();
      if (!state.paired) throw new Error("设备未连接，请重试");
      await onConnected();
    } catch (e) {
      setError(String(e));
      requestAnimationFrame(() => passwordField.current?.focus());
    } finally {
      submitting.current = false;
      setPassword("");
    }
  }

  return (
    <div className="panel cloud-login-card secondary-access">
      <div className="cloud-login-mark"><Cloud size={21} aria-hidden="true" /></div>
      <h2>{expired ? "云端登录已过期" : login ? "登录 TimerBox 云端" : "连接此设备"}</h2>
      <p>{purpose ?? "连接后可以查看云端任务、设备和执行记录。"}</p>
      <form onSubmit={submit} aria-busy={cloud.busy}>
        {server ? <span className="muted cloud-server">服务器 · {server}</span> : cloud.cloud?.default_is_placeholder && <span className="muted cloud-server">请在「设置」中填写云端服务器地址。</span>}
        {cloud.cloud?.insecure && <CloudInsecureNotice />}
        {login ? <>
          <label className="cloud-login-field">
            <span>邮箱</span>
            <input type="email" autoComplete="username" value={email} onChange={(event) => setEmail(event.target.value)} required disabled={cloud.busy} />
          </label>
          <label className="cloud-login-field">
            <span>密码</span>
            <input ref={passwordField} type="password" autoComplete="current-password" value={password} onChange={(event) => setPassword(event.target.value)} required disabled={cloud.busy} />
          </label>
        </> : <strong>{cloud.cloud?.account_email}</strong>}
        {error && <p className="cloud-error" role="alert">{error}</p>}
        <div className="cloud-access-actions">
          {onCancel && <button className="btn btn-ghost" type="button" disabled={cloud.busy} onClick={onCancel}>取消</button>}
          <button className="btn btn-primary" type="submit" disabled={cloud.busy || (login && (!email.trim() || !password))}>
            {cloud.busy ? <span className="spinner" aria-hidden="true" /> : <ShieldCheck size={15} aria-hidden="true" />}
            {cloud.busy ? "正在连接…" : login ? "登录并继续" : "连接此设备"}
          </button>
        </div>
      </form>
      {cloud.cloud?.paired && <p className="hint">此设备已配对。退出个人账号不会停止已托管任务。</p>}
    </div>
  );
}
