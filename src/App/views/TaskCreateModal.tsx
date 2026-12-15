import { useEffect, useRef, useState } from "react";
import candidates from "../../../src-tauri/assets/sites/签到候选.json";
import { Bell, Cloud, Footprints, KeyRound, X } from "lucide-react";
import {
  KIND_LABEL,
  type DailyBinding,
  type DailySite,
  type SiteTemplate,
  type TaskConfig,
  type TaskKind,
} from "../../api";
import type { NewCheckin } from "../meta";
import { useModalFocus } from "../../useModalFocus";
import type { Notify } from "../useToast";
import CheckinForm from "./CheckinForm";

interface Props {
  tasks: TaskConfig[];
  templates: SiteTemplate[];
  onTemplates: (list: SiteTemplate[]) => void;
  newCheckin: NewCheckin | null;
  onNewCheckin: (value: NewCheckin | null) => void;
  onAddTask: (kind: TaskKind, target?: string, binding?: DailyBinding) => Promise<string | undefined>;
  onCreateCheckin: () => Promise<void>;
  onClose: () => void;
  onNotify: Notify;
  checkinForm: React.RefObject<HTMLFormElement | null>;
}

/** 模板健康度提示：只有 `pending` 以上才说话，已验证的站点不需要解释 */
function statusHint(t: SiteTemplate): string | null {
  switch (t.status) {
    case "broken":
      return `「${t.label}」的签到模板已失效，相关任务会被暂停，等模板更新。`;
    case "stale":
      return `「${t.label}」有一段时间没有成功记录，站点可能已经改版。`;
    case "pending":
      return `「${t.label}」的签到方式待验证。先在任务卡单独执行，重启 TimerBox 后在另一天再执行一次。`;
    default:
      return null;
  }
}

/**
 * 新建任务弹窗：类型选择 → 第二步表单（自动签到 / 签到提醒 / 站点授权）。
 * 也承接任务卡「绑定账号」在站点有多种登录方式时的选择步骤。
 * 提交成功由调用方把弹窗关掉（`setShowAddTask(false)`），失败时保留在这里重试。
 */
export default function TaskCreateModal({
  tasks,
  templates,
  onTemplates,
  newCheckin,
  onNewCheckin,
  onAddTask,
  onCreateCheckin,
  onClose,
  onNotify,
  checkinForm,
}: Props) {
  const [manualSite, setManualSite] = useState("");
  const [dailySite, setDailySite] = useState<DailySite>("workbuddy");
  const [target, setTarget] = useState("");
  const [busy, setBusy] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  // ESC 关闭（提交中不可关）、Tab 圈在弹窗内、关闭后焦点还给触发按钮
  useModalFocus(cardRef, onClose, busy, true);

  const accounts = tasks.filter(
    (t) => (t.kind === "daily-checkin" || t.kind === "manual-checkin") && t.site === dailySite,
  );
  const current = accounts.find((t) => t.id === target);
  const original = tasks.find((t) => t.kind === "manual-checkin" && t.site === manualSite);
  const upgradeId = manualSite === "seekai" ? "seekai.daily-checkin" : manualSite === "jianzhile" ? "jianzhile.assisted" : null;
  const upgrade = templates.find((t) => t.id === upgradeId);
  const selected = candidates.find((s) => s.id === manualSite);

  // 步骤切换时原按钮随卸载消失，焦点会落到 body；把焦点拉回卡片，Tab 才不会从头找
  const step = newCheckin
    ? newCheckin.task
      ? "bind-task"
      : "checkin"
    : manualSite === "daily-checkin"
      ? "daily"
      : selected
        ? "manual"
        : "pick";
  useEffect(() => {
    cardRef.current?.focus();
  }, [step]);

  async function createManual() {
    if (busy || !selected) return;
    setBusy(true);
    try {
      await onAddTask("manual-checkin", selected.id);
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  async function submitDaily(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || current?.cloud) return;
    const form = event.currentTarget;
    const fields = new FormData(form);
    const token = String(fields.get("access") ?? "").trim();
    (form.elements.namedItem("access") as HTMLInputElement).value = "";
    if (!token) return;
    setBusy(true);
    try {
      const ok = await onAddTask("daily-checkin", undefined, {
        site: dailySite,
        alias: String(fields.get("alias") ?? ""),
        target: current?.id,
        token,
      });
      if (ok) {
        setTarget("");
        setManualSite("");
      }
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  async function submitCheckin() {
    if (busy) return;
    setBusy(true);
    try {
      await onCreateCheckin();
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  return (
    <div className="modal-overlay" onClick={() => !busy && onClose()}>
      <div
        className="modal-card"
        ref={cardRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="task-create-title"
        tabIndex={-1}
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-head">
          <h2 id="task-create-title">{newCheckin?.task ? "绑定站点账号" : "新建任务"}</h2>
          {!busy && (
            <button type="button" className="icon-btn" onClick={onClose} title="关闭" aria-label="关闭">
              <X size={18} aria-hidden="true" />
            </button>
          )}
        </div>

        <div className="modal-body">
          {!newCheckin && !manualSite && (
            <div className="task-create-flow">
              <div className="task-flow-head">
                <span className="task-flow-step">01</span>
                <div className="task-flow-copy">
                  <strong>选择任务类型</strong>
                  <span>创建后还可以调整执行时间、星期和运行位置。</span>
                </div>
              </div>
              <div className="task-kind-form task-kind-picker">
                {(Object.keys(KIND_LABEL) as TaskKind[]).map((kind) => {
                  const manual = kind === "manual-checkin";
                  const action = kind === "zepp-step" ? "创建" : "继续";
                  const automatic = kind === "daily-checkin";
                  const Icon = automatic ? Cloud : manual ? Bell : kind === "site-checkin" ? KeyRound : Footprints;
                  const description = automatic ? "WorkBuddy、星驰 API · 多账号，本机或云端" : manual ? "星驰 API 等，仅本机提醒" : kind === "site-checkin"
                    ? "绑定账号，跨日验证后按计划签到"
                    : "使用已启用的 Zepp Life 账号同步步数";
                  return (
                    <button
                      key={kind}
                      type="button"
                      className="task-kind-choice"
                      aria-label={
                        KIND_LABEL[kind] + "，" + description + "，" +
                        action
                      }
                      data-description={description}
                      data-action={action}
                      aria-pressed={automatic ? manualSite === kind : manual ? !!selected : kind === "site-checkin" ? newCheckin !== null : undefined}
                      onClick={() => {
                        setTarget(""); setManualSite(automatic ? kind : manual ? candidates[0].id : "");
                        if (manual || automatic) onNewCheckin(null);
                        else void onAddTask(kind);
                      }}
                    >
                      <span className="task-kind-icon"><Icon size={19} aria-hidden="true" /></span>
                      <span className="task-kind-copy">
                        <strong>{KIND_LABEL[kind]}</strong>
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}
          {!newCheckin && manualSite === "daily-checkin" && (
            <div className="task-create-flow task-create-flow-step2">
              <div className="task-flow-head">
                <span className="task-flow-step">02</span>
                <div className="task-flow-copy">
                  <strong>后台自动签到 · 试用</strong>
                  <span>{current ? "更新授权或升级提醒会保留原时间和启用状态。" : "每个账号单独建任务。默认每天 09:00 本机执行，可在任务卡切换到云端。"}</span>
                </div>
                <button type="button" className="link-btn task-flow-back" disabled={busy} onClick={() => setManualSite("")}>上一步</button>
              </div>
              <form className="task-kind-form checkin-form" onSubmit={(event) => void submitDaily(event)}>
                <label className="field"><span>签到平台</span>
                  <select value={dailySite} disabled={busy} onChange={(e) => { setDailySite(e.target.value as DailySite); setTarget(""); }}>
                    <option value="workbuddy">WorkBuddy</option><option value="xingchi">星驰 API</option>
                  </select>
                </label>
                <label className="field"><span>账号任务</span>
                  <select value={current?.id ?? ""} disabled={busy} onChange={(e) => setTarget(e.target.value)}>
                    <option value="">添加新账号</option>
                    {accounts.map((t) => <option key={t.id} value={t.id}>{t.name} · {t.kind === "manual-checkin" ? "升级提醒" : "更新授权"}</option>)}
                  </select>
                </label>
                {current?.cloud ? <p className="hint">请先将此账号切回本机，更新授权后再切回云端。</p> : <>
                  {current?.kind !== "daily-checkin" && <label className="field"><span>账号昵称</span>
                    <input key={dailySite + target} name="alias" placeholder="例如 主号" required maxLength={24} disabled={busy} />
                  </label>}
                  <label className="field"><span>{dailySite === "workbuddy" ? "WorkBuddy 访问令牌" : "星驰面板访问令牌"}</span>
                    <input key={dailySite + target} name="access" type="password" required autoComplete="off" maxLength={4096} disabled={busy} />
                  </label>
                  <p className="hint">仅使用本人获准用于签到的令牌。先只读验证，保存到系统凭据库。切换云端时才会上传，过期需重新授权。</p>
                  <button type="submit" className="btn btn-primary" disabled={busy}>{busy ? "正在验证…" : current?.kind === "manual-checkin" ? "验证并升级提醒" : current ? "验证并更新授权" : "验证并创建任务"}</button>
                </>}
              </form>
            </div>
          )}
          {!newCheckin && selected && (
            <div className="task-create-flow task-create-flow-step2">
              <div className="task-flow-head">
                <span className="task-flow-step">02</span>
                <div className="task-flow-copy"><strong>选择签到提醒</strong>
                  <span>每天 09:00 本机提醒，可调整时间。需自行签到并确认，暂不自动领取。</span>
                </div>
                <button type="button" className="link-btn task-flow-back" disabled={busy} onClick={() => setManualSite("")}>上一步</button>
              </div>
              <div className="task-kind-form checkin-form">
                <label className="field"><span>提醒目标</span>
                  <select value={manualSite} disabled={busy} onChange={(event) => setManualSite(event.target.value)}>
                    {candidates.map((s) => <option key={s.id} value={s.id}>{s.label}</option>)}
                  </select>
                </label>
                <p className="hint">{selected.origin} · {selected.note}</p>
                {original && upgrade ? (
                  <button type="button" className="btn btn-primary" disabled={busy} onClick={() => {
                    setManualSite("");
                    onNewCheckin({ template: upgrade.id, method: upgrade.methods[0].id, task: original.id });
                  }}>绑定账号并升级原提醒</button>
                ) : <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void createManual()}>创建提醒</button>}
              </div>
            </div>
          )}
          {newCheckin && (
            <div className="task-create-flow task-create-flow-step2">
              <div className="task-flow-head">
                <span className="task-flow-step">02</span>
                <div className="task-flow-copy">
                  <strong>{newCheckin.task ? "为任务绑定站点账号" : "选择站点并授权"}</strong>
                  <span>
                    {newCheckin.task
                      ? "登录完成后，当前任务将使用这个站点账号。"
                      : "登录会在独立浏览器窗口中完成，成功后自动创建任务。"}
                  </span>
                </div>
                {!newCheckin.task && (
                  <button
                    type="button"
                    className="link-btn task-flow-back"
                    disabled={busy}
                    onClick={() => onNewCheckin(null)}
                  >
                    上一步
                  </button>
                )}
              </div>
              <CheckinForm
                templates={templates}
                value={newCheckin}
                onChange={onNewCheckin}
                onTemplates={onTemplates}
                hint={statusHint}
                formRef={checkinForm}
                busy={busy}
                onSubmit={() => void submitCheckin()}
                notify={onNotify}
              />
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
