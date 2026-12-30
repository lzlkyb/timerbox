import "./secondary.css";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Cloud, ShieldCheck } from "lucide-react";
import { api, type CloudTrial } from "../../api";
import CloudInsecureNotice from "../CloudInsecureNotice";
import type { CloudCtl } from "../useCloud";
import PasswordField from "../../PasswordField";

interface Props {
  cloud: CloudCtl;
  expired?: boolean;
  purpose?: string;
  onConnected: () => void | Promise<void>;
  onCancel?: () => void;
  /** 注册成功且获得注册赠礼时的全局提示（弹窗关闭后仍能看到） */
  onNotice?: (text: string) => void;
}

/** 注册与找回密码的最短密码长度（与云端 `auth::valid_password` 一致）。 */
const MIN_PASSWORD = 10;
/**
 * 免费套餐额度说明（与云端 `membership.rs` 的 Free 档一致）：
 * 会员开关打开前沿用旧额度（10 任务 / 5 凭据 / 30 次），打开后按新方案（1 任务 / 3 账号 / 30 次）。
 * 旧服务端没有 `membership_enabled` 字段，按关闭处理。
 */
const FREE_PLAN_HINT_LEGACY = "免费套餐：10 个任务 · 5 条凭据 · 每天 30 次云端执行";
const FREE_PLAN_HINT = "免费套餐：1 个云端任务 · 3 个云端账号 · 每天 30 次云端执行";
/** 新用户注册赠送（方案 §3.8）：会员开关打开时注册即赠 1 个月 Starter。 */
const REGISTER_GIFT_HINT = "新用户注册赠送 1 个月 Starter 会员（轻享版）";

type Mode = "login" | "register" | "reset";

/** 任务卡与云端中心共用表单，关闭时卸载，避免下次打开还带着上一次的输入。 */
export default function CloudAccess({ cloud, expired, purpose, onConnected, onCancel, onNotice }: Props) {
  const submitting = useRef(false);
  const passwordField = useRef<HTMLInputElement>(null);
  const [email, setEmail] = useState(cloud.cloud?.account_email || cloud.cloud?.email || "");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [error, setError] = useState("");
  const [mode, setMode] = useState<Mode>("login");
  // null = 尚未探测成功（探测中或探测失败）。只有云端明确说没开放注册才是 false，
  // 网络抖动不把注册入口藏起来。
  const [registerOpen, setRegisterOpen] = useState<boolean | null>(null);
  // 会员开关是否打开（决定免费额度口径与注册赠送说明）；旧服务端没有该字段，按关闭处理。
  const [trial, setTrial] = useState<CloudTrial | null>(null);
  const [membershipOn, setMembershipOn] = useState(false);
  const [code, setCode] = useState("");
  const [referral, setReferral] = useState(() => {
    // 推荐链接 `?ref=CODE` 带入的推荐码（方案 §3.11），用户可改或留空
    if (typeof window === "undefined") return "";
    try {
      return (new URLSearchParams(window.location.search).get("ref") ?? "").trim().toUpperCase();
    } catch {
      return "";
    }
  });
  const [terms, setTerms] = useState(false);
  const [notice, setNotice] = useState("");
  // 冷却按邮箱记：发错邮箱后改对可以立刻重发，不用干等 60 秒。
  const [cooldownUntil, setCooldownUntil] = useState(0);
  const [cooldownEmail, setCooldownEmail] = useState("");
  const [now, setNow] = useState(() => Date.now());
  const [sendingCode, setSendingCode] = useState(false);
  const login = !cloud.cloud?.logged_in || expired;
  const server = cloud.cloud?.origin || (!cloud.cloud?.default_is_placeholder && cloud.cloud?.default_origin);
  const probeOrigin = cloud.cloud?.origin
    || cloud.origin
    || (cloud.cloud?.default_is_placeholder ? "" : cloud.cloud?.default_origin)
    || "";
  const normalizedEmail = email.trim().toLowerCase();
  const cooldown = cooldownEmail === normalizedEmail && cooldownUntil > now
    ? Math.ceil((cooldownUntil - now) / 1000)
    : 0;
  const canRegister = Boolean(probeOrigin) && registerOpen !== false;
  const activeMode: Mode = mode === "register" && !canRegister ? "login" : mode;
  const registering = login && activeMode === "register";
  const resetting = login && activeMode === "reset";
  const needsPassword = registering || resetting;
  const passwordChars = Array.from(password).length;
  const passwordShort = needsPassword && passwordChars < MIN_PASSWORD && passwordChars > 0;
  const officialServer = Boolean(server) && server === (cloud.cloud?.default_origin || "");

  // 只有云端明确声明开放注册（register_open）才隐藏注册入口；旧服务端返回缺字段按未开放处理，
  // 探测失败则保留入口，由提交时的服务端错误兜底。
  useEffect(() => {
    setTrial(null);
    setRegisterOpen(null);
    setMembershipOn(false);
    if (!login || expired || !probeOrigin) return;
    let alive = true;
    api.testCloud(probeOrigin)
      .then((meta) => {
        if (!alive) return;
        setTrial(meta.trial ?? null);
        setRegisterOpen(Boolean(meta.register_open));
        setMembershipOn(Boolean(meta.membership_enabled));
      })
      .catch(() => { if (alive) setRegisterOpen(null); });
    return () => { alive = false; };
  }, [login, expired, probeOrigin]);

  useEffect(() => {
    if (cooldownUntil <= Date.now()) return;
    const timer = window.setTimeout(() => setNow(Date.now()), 1000);
    return () => window.clearTimeout(timer);
  }, [cooldownUntil, now]);

  function switchMode(next: Mode) {
    setMode(next);
    setError("");
    setNotice("");
    setCode("");
    setTerms(false);
    setShowPassword(false);
    setPassword("");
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
      const message = resetting
        ? await cloud.sendResetCode(email.trim())
        : await cloud.sendRegisterCode(email.trim());
      setNotice(message);
      setCooldownEmail(normalizedEmail);
      setCooldownUntil(Date.now() + 60_000);
      setNow(Date.now());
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
    if (needsPassword) {
      if (!email.trim()) return;
      if (!code.trim()) { setError("请先填写邮箱验证码"); return; }
      if (passwordChars < MIN_PASSWORD) { setError(`密码至少 ${MIN_PASSWORD} 位`); return; }
      if (registering && !terms) { setError("请先阅读并同意服务条款与隐私说明"); return; }
    } else if (!email.trim() || !password) {
      return;
    }
    submitting.current = true;
    setError("");
    try {
      let state = registering
        ? await cloud.register(email.trim(), code.trim(), password, terms, referral.trim())
        : resetting
          ? await cloud.resetPassword(email.trim(), code.trim(), password)
          : await cloud.login(email.trim(), password);
      if (!state.paired) state = await cloud.connectDevice();
      if (!state.paired) throw new Error("设备未连接，请重试");
      const gift = registering ? state.register_gift : null;
      await onConnected();
      // 注册反馈不会替用户确认任务交接。
      if (registering && trial?.state === "eligible") onNotice?.("注册成功，首次成功托管后开始计时，不自动扣款");
      if (gift?.granted) {
        onNotice?.(`注册成功，已赠送 ${gift.months} 个月 ${gift.tier_name} 会员（${gift.tier_subtitle}）`);
      }
    } catch (e) {
      setError(String(e));
      requestAnimationFrame(() => passwordField.current?.focus());
    } finally {
      submitting.current = false;
      setPassword("");
    }
  }

  const canSubmit = needsPassword
    ? Boolean(email.trim() && code.trim() && passwordChars >= MIN_PASSWORD && (!registering || terms))
    : Boolean(email.trim() && password);

  const title = registering
    ? "注册 TimerBox 云端账号"
    : resetting
      ? "找回密码"
      : expired
        ? "云端登录已过期"
        : login
          ? "登录 TimerBox 云端"
          : "连接此设备";
  const intro = registering
    ? "用邮箱验证码注册新账号，注册后自动登录并连接这台设备。"
    : resetting
      ? "用邮箱验证码设置新密码，重置后自动登录并连接这台设备。"
      : purpose ?? "电脑关机也能按时执行，任务和执行记录集中查看。";

  return (
    <div className="panel cloud-login-card secondary-access">
      <div className="cloud-login-mark"><Cloud size={21} aria-hidden="true" /></div>
      <h2>{title}</h2>
      <p>{intro}</p>
      {trial && !resetting && <div className="trial-intro">
        {trial.state === "eligible" ? <><strong>首次成功托管，免费体验 {trial.days} 天</strong>
          <span>{trial.tasks} 项任务 · {trial.accounts} 个账号 · 每天执行 {trial.runs} 次</span>
          <span>注册不计时，到期不扣款。本地永久免费。</span></> : trial.state === "full" ? "今日体验名额已满，可明天再试。本地永久免费。" : "新体验暂未开放，本地功能永久免费。"}
      </div>}
      {login && !expired && canRegister && !resetting && (
        <div className="secondary-options cloud-mode-tabs" role="group" aria-label="登录或注册">
          <button type="button" aria-pressed={activeMode === "login"} disabled={cloud.busy} onClick={() => switchMode("login")}>登录</button>
          <button type="button" aria-pressed={activeMode === "register"} disabled={cloud.busy} onClick={() => switchMode("register")}>注册新账号</button>
        </div>
      )}
      <form onSubmit={submit} aria-busy={cloud.busy}>
        {server
          ? <span className="muted cloud-server">{officialServer ? "TimerBox 官方云端" : "服务器 · " + server}</span>
          : cloud.cloud?.default_is_placeholder && <span className="muted cloud-server">请在「设置」中填写云端服务器地址。</span>}
        {cloud.cloud?.insecure && <CloudInsecureNotice />}
        {login ? <>
          <label className="cloud-login-field">
            <span>邮箱</span>
            <input type="email" autoComplete={needsPassword ? "email" : "username"} value={email} onChange={(event) => setEmail(event.target.value)} required disabled={cloud.busy} />
          </label>
          {needsPassword && <div className="cloud-code-row">
            <label className="cloud-login-field">
              <span>邮箱验证码</span>
              <input inputMode="numeric" autoComplete="one-time-code" maxLength={6} placeholder="6 位数字" value={code} onChange={(event) => {
                const digits = event.target.value.replace(/\D/g, "");
                setCode(digits);
                if (digits.length === 6) passwordField.current?.focus();
              }} required disabled={cloud.busy} />
            </label>
            <button className="btn btn-ghost" type="button" onClick={() => void sendCode()} disabled={cloud.busy || sendingCode || cooldown > 0 || !email.trim()}>
              {sendingCode ? "发送中…" : cooldown > 0 ? `${cooldown}s 后重发` : "发送验证码"}
            </button>
          </div>}
          <label className="cloud-login-field">
            <span>{registering ? "设置密码" : resetting ? "新密码" : "密码"}</span>
            <PasswordField
              ref={passwordField}
              wrapperClassName="cloud-password-row"
              toggleClassName="btn btn-ghost cloud-password-toggle"
              visible={showPassword}
              onToggle={() => setShowPassword((v) => !v)}
              showToggle={needsPassword}
              toggleDisabled={cloud.busy}
              autoComplete={needsPassword ? "new-password" : "current-password"}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              required
              minLength={needsPassword ? MIN_PASSWORD : undefined}
              disabled={cloud.busy}
            />
          </label>
          {needsPassword && <p className={"cloud-register-hint" + (passwordShort ? " is-error" : "")}>
            {passwordChars >= MIN_PASSWORD
              ? `密码长度已满足（${passwordChars} 位）`
              : `密码至少 ${MIN_PASSWORD} 位（已输入 ${passwordChars} 位）`}
          </p>}
          {registering && <>
            {!trial && registerOpen && <p className="cloud-register-hint">{membershipOn ? `${FREE_PLAN_HINT}；${REGISTER_GIFT_HINT}` : FREE_PLAN_HINT_LEGACY}</p>}
            <details className="cloud-terms-doc" open={referral.length > 0 || undefined}>
              <summary>填写推荐码（选填）</summary>
            <label className="cloud-login-field">
              <span>推荐码（选填）</span>
              <input
                value={referral}
                onChange={(event) => setReferral(event.target.value.replace(/[^a-zA-Z0-9]/g, "").toUpperCase().slice(0, 8))}
                placeholder="好友分享的 8 位推荐码"
                maxLength={8}
                autoComplete="off"
                disabled={cloud.busy}
              />
            </label>
            <p className="cloud-register-hint">{trial ? "你首次付费后，邀请人可获得会员奖励。" : "填写有效推荐码后，好友在你首次绑定设备或完成一次云端任务后可获得奖励；不影响你的注册福利。"}</p>
            </details>
            <label className="cloud-terms">
              <input type="checkbox" checked={terms} onChange={(event) => setTerms(event.target.checked)} disabled={cloud.busy} />
              <span>我已阅读并同意 TimerBox 的《服务条款》与《隐私说明》</span>
            </label>
            <details className="cloud-terms-doc">
              <summary>查看条款与隐私要点</summary>
              <p>服务内容：按你的计划自动完成站点签到与步数同步，电脑关机时由云端代为执行。你的责任：上传的凭据须属于你本人或已获授权，不得规避站点访问限制。凭据只以密文保存，可随时撤销。执行结果不承诺百分之百成功，积分等权益以站点记录为准。你可以随时注销账号，注销后任务、运行记录与凭据会被删除。</p>
              {trial && <p>为防止重复领取，邮箱和可识别的平台账号会生成防重摘要，最后登记后保留 180 天，注销后仍按期清除。</p>}
              <p>隐私：云端保存账号邮箱与密码哈希、你主动上传的任务计划、凭据密文、运行记录与设备信息。桌面端在未登录时也会自动汇总活跃安装、登录状态、本机自动执行、系统和软件版本，不含账号或固定设备标识。不读取浏览器历史，托管所需授权须经你确认，不把数据卖给任何人。完整文本见云端网页的服务条款与隐私说明页。</p>
            </details>
          </>}
          {resetting && <p className="cloud-register-hint">验证码 10 分钟内有效；重置后其他设备上的云端登录会失效。</p>}
        </> : <strong>{cloud.cloud?.account_email}</strong>}
        {notice && <p className="cloud-msg cloud-msg-success" role="status">{notice}</p>}
        {error && <p className="cloud-error" role="alert">{error}</p>}
        <div className="cloud-access-actions">
          {onCancel && <button className="btn btn-ghost" type="button" disabled={cloud.busy} onClick={onCancel}>取消</button>}
          <button className="btn btn-primary" type="submit" disabled={cloud.busy || (login && !canSubmit)}>
            {cloud.busy ? <span className="spinner" aria-hidden="true" /> : <ShieldCheck size={15} aria-hidden="true" />}
            {cloud.busy ? "正在连接…" : registering ? "注册并继续" : resetting ? "重置并登录" : login ? "登录并继续" : "连接此设备"}
          </button>
        </div>
      </form>
      {login && !expired && (
        <div className="cloud-login-links">
          {!needsPassword && (
            <button className="btn btn-ghost btn-sm cloud-link" type="button" disabled={cloud.busy} onClick={() => switchMode("reset")}>
              忘记密码？
            </button>
          )}
          {needsPassword && (resetting || !canRegister) && (
            <button className="btn btn-ghost btn-sm cloud-link" type="button" disabled={cloud.busy} onClick={() => switchMode("login")}>
              已有账号？去登录
            </button>
          )}
        </div>
      )}
      {cloud.cloud?.paired && <p className="hint">此设备已配对。退出个人账号不会停止已托管任务。</p>}
    </div>
  );
}
