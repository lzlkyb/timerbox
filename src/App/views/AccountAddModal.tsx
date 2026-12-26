import { useEffect, useRef, useState } from "react";
import { ArrowLeft, CalendarCheck, KeyRound, X } from "lucide-react";
import { useModalFocus } from "../../useModalFocus";
import { exitMotion } from "../../motion";
import type { DailySite } from "../../api";
import { ackZeppSteps, ZeppSteps, type ZeppChecks } from "../../ZeppSteps";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";
import PasswordField from "../../PasswordField";

interface Props {
  user: string;
  password: string;
  onUser: (value: string) => void;
  onPassword: (value: string) => void;
  /** 提交保存；成功后由调用方关闭弹窗，失败时留在弹窗内重试 */
  onAdd: () => Promise<void> | void;
  onClose: () => void;
  onAddDaily: (site: DailySite) => void;
  onAddWebsite: () => void;
}

const platforms: [DailySite, string, string][] = [
  ["workbuddy", "WorkBuddy", "账号登录"],
  ["workbuddy-ai", "WorkBuddy 国际版", "账号登录"],
  ["xingchi", "星驰 API", "登录后自动续期"],
  ["minimax", "MiniMax Code", "浏览器确认，每天领积分"],
  ["modelscope", "魔搭 ModelScope", "粘贴 ms- 令牌，每天领魔粒"],
  ["agentrouter-claim", "AgentRouter · 自动领取", "领取并核对到账"],
  ["agentrouter", "AgentRouter · 仅核验", "只查到账，不自动领取"],
];

export default function AccountAddModal({
  user,
  password,
  onUser,
  onPassword,
  onAdd,
  onClose,
  onAddDaily,
  onAddWebsite,
}: Props) {
  const [step, setStep] = useState<"choose" | "zepp">("choose");
  const [busy, setBusy] = useState(false);
  const [checks, setChecks] = useState<ZeppChecks>([false, false]);
  const [showPassword, setShowPassword] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  // ESC 关闭（保存中不可关）、Tab 圈在弹窗内、关闭后焦点还给触发按钮
  const dismiss = () => exitMotion(cardRef.current, onClose);
  useModalFocus(cardRef, dismiss, busy, true);

  async function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    try {
      // 两步都勾了：说明用户已完成首次准备，新建刷步任务时不再自动展开引导
      if (checks[0] && checks[1]) ackZeppSteps();
      await onAdd();
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  return (
    <div className="modal-overlay" onClick={() => !busy && dismiss()}>
      <div
        className="modal-card modal-card-sm account-add-dialog"
        ref={cardRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="account-add-title"
        tabIndex={-1}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-head">
          <h2 id="account-add-title">{step === "choose" ? "添加账号" : "添加 Zepp Life 账号"}</h2>
          {!busy && (
            <button type="button" className="icon-btn" onClick={dismiss} title="关闭" aria-label="关闭">
              <X size={18} aria-hidden="true" />
            </button>
          )}
        </div>
        {step === "choose" ? <div className="modal-body account-add-choices">
          <div className="account-add-types">
            <button type="button" className="account-add-choice" onClick={() => setStep("zepp")}>
              <span className="account-add-icon"><SiteLogo brand={siteBrand("zepp")!} size="sm" /></span>
              <span><strong>Zepp Life 刷步账号</strong><small>先保存账号，再建刷步任务</small></span>
            </button>
            <button type="button" className="account-add-choice" onClick={onAddWebsite}>
              <span className="account-add-icon"><KeyRound size={18} aria-hidden="true" /></span>
              <span><strong>网站授权</strong><small>登录网站，绑定或创建任务</small></span>
            </button>
          </div>
          <div className="account-add-group-label"><strong>签到平台</strong>授权后同时创建定时任务</div>
          <div className="account-add-platforms">
            {platforms.map(([site, name, hint]) => <button key={site} type="button" onClick={() => onAddDaily(site)}>
              <span className="account-add-platform"><SiteLogo brand={siteBrand(site)!} size="sm" /><strong>{name}</strong></span>
              <small>{hint}</small>
            </button>)}
          </div>
          <p className="account-add-hint"><CalendarCheck size={15} aria-hidden="true" />默认在本机执行，可在计划页切换到云端。</p>
        </div> : <form className="modal-body account-add-form" onSubmit={(event) => void submit(event)}>
          <button type="button" className="account-add-back" disabled={busy} onClick={() => { setShowPassword(false); setStep("choose"); }}><ArrowLeft size={15} aria-hidden="true" />返回账号类型</button>
          <label className="field">
            <span>邮箱或手机号</span>
            <input
              autoFocus
              required
              id="account-add-user"
              autoComplete="username"
              value={user}
              disabled={busy}
              onChange={(event) => onUser(event.target.value)}
            />
          </label>
          <label className="field">
            <span>Zepp Life 密码</span>
            <PasswordField
              id="account-add-password"
              visible={showPassword}
              onToggle={() => setShowPassword((visible) => !visible)}
              toggleDisabled={busy}
              autoComplete="current-password"
              value={password}
              disabled={busy}
              onChange={(event) => onPassword(event.target.value)}
            />
          </label>
          <div>
            <ZeppSteps checks={checks} onCheck={setChecks} />
            <p className="account-add-hint">同步到支付宝也需在「我的 → 第三方接入」中绑定。</p>
          </div>
          <div className="modal-actions">
            <button type="button" className="btn btn-ghost" onClick={dismiss} disabled={busy}>
              取消
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy}>
              {busy ? "保存中…" : "保存账号"}
            </button>
          </div>
        </form>}
      </div>
    </div>
  );
}
