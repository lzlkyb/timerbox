import { useEffect, useRef, useState } from "react";
import { ArrowLeft, CalendarCheck, KeyRound, Monitor, X } from "lucide-react";
import { useModalFocus } from "../../useModalFocus";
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

/** 添加 Zepp Life 账号：字段少，放进小弹窗，不再占用账号列表顶部 */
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
  useModalFocus(cardRef, onClose, busy, true);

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
          <h2 id="account-add-title">{step === "choose" ? "添加哪类账号？" : "添加 Zepp Life 账号"}</h2>
          {!busy && (
            <button type="button" className="icon-btn" onClick={onClose} title="关闭" aria-label="关闭">
              <X size={18} aria-hidden="true" />
            </button>
          )}
        </div>
        {step === "choose" ? <div className="modal-body account-add-choices">
          <p className="account-add-intro">选择要使用的平台。账号信息只在对应流程中填写。</p>
          <button type="button" className="account-add-choice" onClick={() => setStep("zepp")}>
            <span className="account-add-icon"><SiteLogo brand={siteBrand("zepp")!} size="sm" /></span>
            <span><strong>Zepp Life 刷步账号</strong><small>单独保存账号，用于创建刷步任务。</small></span>
          </button>
          <div className="account-add-group-label">签到平台（授权后同时创建定时任务）</div>
          <div className="account-add-platforms">
            <button type="button" onClick={() => onAddDaily("workbuddy")}><span className="account-add-platform"><SiteLogo brand={siteBrand("workbuddy")!} size="sm" /><strong>WorkBuddy</strong></span><small>账号登录</small></button>
            <button type="button" onClick={() => onAddDaily("workbuddy-ai")}><span className="account-add-platform"><SiteLogo brand={siteBrand("workbuddy")!} size="sm" /><strong>WorkBuddy 国际版</strong></span><small>账号登录</small></button>
            <button type="button" onClick={() => onAddDaily("xingchi")}><span className="account-add-platform"><SiteLogo brand={siteBrand("xingchi")!} size="sm" /><strong>星驰 API</strong></span><small>登录一次，长期自动续期</small></button>
            <button type="button" onClick={() => onAddDaily("minimax")}><span className="account-add-platform"><SiteLogo brand={siteBrand("minimax")!} size="sm" /><strong>MiniMax Code</strong></span><small>浏览器确认一次，每天领积分</small></button>
            <button type="button" onClick={() => onAddDaily("modelscope")}><span className="account-add-platform"><SiteLogo brand={siteBrand("modelscope")!} size="sm" /><strong>魔搭 ModelScope</strong></span><small>贴 ms- 令牌，每天领魔粒换 API 额度</small></button>
            <button type="button" onClick={() => onAddDaily("agentrouter-claim")}><span className="account-add-platform"><SiteLogo brand={siteBrand("agentrouter")!} size="sm" /><strong>AgentRouter · 自动领取</strong></span><small>自动领取并核对到账</small></button>
            <button type="button" onClick={() => onAddDaily("agentrouter")}><span className="account-add-platform"><SiteLogo brand={siteBrand("agentrouter")!} size="sm" /><strong>AgentRouter · 仅核验</strong></span><small>只检查到账状态，不自动领取</small></button>
          </div>
          <p className="account-add-hint"><CalendarCheck size={15} aria-hidden="true" />任务默认在本机执行；创建后可在计划页切换到云端。</p>
          <button type="button" className="account-add-choice" onClick={onAddWebsite}>
            <span className="account-add-icon"><KeyRound size={18} aria-hidden="true" /></span>
            <span><strong>网站授权</strong><small>登录网站并绑定或创建对应任务。</small></span>
            <Monitor size={16} aria-hidden="true" />
          </button>
        </div> : <form className="modal-body account-add-form" onSubmit={(event) => void submit(event)}>
          <button type="button" className="account-add-back" onClick={() => setStep("choose")}><ArrowLeft size={15} aria-hidden="true" />返回账号类型</button>
          <label className="field">
            <span>邮箱或手机号</span>
            <input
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
          <ZeppSteps checks={checks} onCheck={setChecks} />
          <div className="modal-actions">
            <button type="button" className="btn btn-ghost" onClick={onClose} disabled={busy}>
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
