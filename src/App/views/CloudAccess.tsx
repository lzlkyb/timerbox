import "./secondary.css";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Cloud, ShieldCheck } from "lucide-react";
import { api } from "../../api";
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
  const [mode, setMode] = useState<"login" | "register">("login");
  const [registerOpen, setRegisterOpen] = useState(false);
  const [code, setCode] = useState("");
  const [passwordConfirm, setPasswordConfirm] = useState("");
  const [terms, setTerms] = useState(false);
  const [notice, setNotice] = useState("");
  const [cooldown, setCooldown] = useState(0);
  const [sendingCode, setSendingCode] = useState(false);
  const login = !cloud.cloud?.logged_in || expired;
  const server = cloud.cloud?.origin || (!cloud.cloud?.default_is_placeholder && cloud.cloud?.default_origin);
  const probeOrigin = cloud.cloud?.origin
    || cloud.origin
    || (cloud.cloud?.default_is_placeholder ? "" : cloud.cloud?.default_origin)
    || "";
  const registering = login && mode === "register" && registerOpen;

  // 只有云端明确声明开放注册（register_open）才露出注册入口；旧服务端或连不上时按未开放处理。
  useEffect(() => {
    if (!login || expired || !probeOrigin) {
      setRegisterOpen(false);
      return;
    }
    let alive = true;
    api.testCloud(probeOrigin)
      .then((meta) => { if (alive) setRegisterOpen(Boolean(meta.register_open)); })
      .catch(() => { if (alive) setRegisterOpen(false); });
    return () => { alive = false; };
  }, [login, expired, probeOrigin]);

  useEffect(() => {
    if (cooldown <= 0) return;
    const timer = window.setTimeout(() => setCooldown((c) => Math.max(0, c - 1)), 1000);
    return () => window.clearTimeout(timer);
  }, [cooldown]);

  function switchMode(next: "login" | "register") {
    setMode(next);
    setError("");
    setNotice("");
    setCode("");
    setPasswordConfirm("");
    setTerms(false);
  }

  async function sendCode() {
    if (cloud.busy || sendingCode || cooldown > 0 || submitting.current) return;
    if (!email.trim()) {
      setError("请先填写邮箱");
      return;
    }
    setError("");
    setSendingCode(true);
    try {
      const message = await cloud.sendRegisterCode(email.trim());
      setNotice(message);
      setCooldown(60);
    } catch (e) {
      setError(String(e));
    } finally {
      setSendingCode(false);
    }
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (submitting.current || cloud.busy) return;
    if (!login) {
      submitting.current = true;
      setError("");
      try {
        let state = await cloud.connectDevice();
        if (!state.paired) throw new Error("设备未连接，请重试");
        await onConnected();
      } catch (e) {
        setError(String(e));
      } finally {
        submitting.current = false;
      }
      return;
    }
    if (registering) {
      if (!email.trim()) return;
      if (!code.trim()) { setError("请先填写邮箱验证码"); return; }
      if (password.length < 10) { setError("密码至少 10 位"); return; }
      if (password !== passwordConfirm) { setError("两次输入的密码不一致"); return; }
      if (!terms) { setError("请先阅读并同意服务条款与隐私说明"); return; }
    } else if (!email.trim() || !password) {
      return;
    }
    submitting.current = true;
    setError("");
    try {
      let state = registering
        ? await cloud.register(email.trim(), code.trim(), password, passwordConfirm, terms)
        : await cloud.login(email.trim(), password);
      if (!state.paired) state = await cloud.connectDevice();
      if (!state.paired) throw new Error("设备未连接，请重试");
      await onConnected();
    } catch (e) {
      setError(String(e));
      requestAnimationFrame(() => passwordField.current?.focus());
    } finally {
      submitting.current = false;
      setPassword("");
      setPasswordConfirm("");
    }
  }

  const canSubmit = registering
    ? Boolean(email.trim() && code.trim() && password && passwordConfirm && terms)
    : Boolean(email.trim() && password);

  return (
    <div className="panel cloud-login-card secondary-access">
      <div className="cloud-login-mark"><Cloud size={21} aria-hidden="true" /></div>
      <h2>{registering ? "注册 TimerBox 云端账号" : expired ? "云端登录已过期" : login ? "登录 TimerBox 云端" : "连接此设备"}</h2>
      <p>{registering
        ? "用邮箱验证码注册新账号（免费套餐），注册后自动登录并连接这台设备。"
        : purpose ?? "连接后可以查看云端任务、设备和执行记录。"}</p>
      <form onSubmit={submit} aria-busy={cloud.busy}>
        {server ? <span className="muted cloud-server">服务器 · {server}</span> : cloud.cloud?.default_is_placeholder && <span className="muted cloud-server">请在「设置」中填写云端服务器地址。</span>}
        {cloud.cloud?.insecure && <CloudInsecureNotice />}
        {login ? <>
          <label className="cloud-login-field">
            <span>邮箱</span>
            <input type="email" autoComplete={registering ? "email" : "username"} value={email} onChange={(event) => setEmail(event.target.value)} required disabled={cloud.busy} />
          </label>
          {registering && <div className="cloud-code-row">
            <label className="cloud-login-field">
              <span>邮箱验证码</span>
              <input inputMode="numeric" autoComplete="one-time-code" maxLength={6} placeholder="6 位数字" value={code} onChange={(event) => setCode(event.target.value.replace(/\D/g, ""))} required disabled={cloud.busy} />
            </label>
            <button className="btn btn-ghost" type="button" onClick={() => void sendCode()} disabled={cloud.busy || sendingCode || cooldown > 0 || !email.trim()}>
              {sendingCode ? "发送中…" : cooldown > 0 ? `${cooldown}s 后重发` : "发送验证码"}
            </button>
          </div>}
          <label className="cloud-login-field">
            <span>{registering ? "设置密码" : "密码"}</span>
            <input ref={passwordField} type="password" autoComplete={registering ? "new-password" : "current-password"} value={password} onChange={(event) => setPassword(event.target.value)} required minLength={registering ? 10 : undefined} disabled={cloud.busy} />
          </label>
          {registering && <>
            <label className="cloud-login-field">
              <span>确认密码</span>
              <input type="password" autoComplete="new-password" value={passwordConfirm} onChange={(event) => setPasswordConfirm(event.target.value)} required disabled={cloud.busy} />
            </label>
            <p className="cloud-register-hint">密码至少 10 位；验证码 10 分钟内有效。</p>
            <label className="cloud-terms">
              <input type="checkbox" checked={terms} onChange={(event) => setTerms(event.target.checked)} disabled={cloud.busy} />
              <span>我已阅读并同意 TimerBox 的《服务条款》与《隐私说明》</span>
            </label>
            <details className="cloud-terms-doc">
              <summary>查看条款与隐私要点</summary>
              <p>服务内容：按你的计划自动完成站点签到与步数同步，电脑关机时由云端代为执行。你的责任：上传的凭据须属于你本人或已获授权，不得规避站点访问限制。凭据只以密文保存，可随时撤销。执行结果不承诺百分之百成功，积分等权益以站点记录为准。你可以随时注销账号，注销后任务、运行记录与凭据会被删除。</p>
              <p>隐私：只收集账号邮箱与密码哈希、你主动上传的任务计划、凭据密文、运行记录与设备信息；不读取浏览器历史与站点密码，不把数据卖给任何人。完整文本见云端网页的服务条款与隐私说明页。</p>
            </details>
          </>}
        </> : <strong>{cloud.cloud?.account_email}</strong>}
        {notice && <p className="cloud-msg cloud-msg-success" role="status">{notice}</p>}
        {error && <p className="cloud-error" role="alert">{error}</p>}
        <div className="cloud-access-actions">
          {onCancel && <button className="btn btn-ghost" type="button" disabled={cloud.busy} onClick={onCancel}>取消</button>}
          <button className="btn btn-primary" type="submit" disabled={cloud.busy || (login && !canSubmit)}>
            {cloud.busy ? <span className="spinner" aria-hidden="true" /> : <ShieldCheck size={15} aria-hidden="true" />}
            {cloud.busy ? "正在连接…" : registering ? "注册并继续" : login ? "登录并继续" : "连接此设备"}
          </button>
        </div>
      </form>
      {login && !expired && (registerOpen || mode === "register") && (
        <button className="btn btn-ghost cloud-mode-toggle" type="button" disabled={cloud.busy} onClick={() => switchMode(registering ? "login" : "register")}>
          {registering ? "已有账号？去登录" : "没有账号？注册新账号"}
        </button>
      )}
      {cloud.cloud?.paired && <p className="hint">此设备已配对。退出个人账号不会停止已托管任务。</p>}
    </div>
  );
}
