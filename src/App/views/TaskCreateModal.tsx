import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import candidates from "../../../src-tauri/assets/sites/签到候选.json";
import { Bell, ChevronDown, ChevronRight, CircleHelp, CircleAlert, Settings2, SlidersHorizontal, ChartNoAxesColumnIncreasing, Footprints, KeyRound, Monitor, X, CalendarCheck } from "lucide-react";
import {
  KIND_LABEL,
  PASSWORD_SITES,
  api,
  maskUser,
  type Account,
  type DailyBinding,
  type DailySite,
  type LoginStrategy,
  type Schedule,
  type SiteTemplate,
  type TaskConfig,
  type TaskKind,
} from "../../api";
import type { NewCheckin } from "../meta";
import { useModalFocus } from "../../useModalFocus";
import BaseDialog from "../../BaseDialog";
import type { Notify } from "../useToast";
import CheckinForm from "./CheckinForm";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";
import WorkbuddyLogin, { type WorkbuddyLoginHandle } from "./WorkbuddyLogin";
import XingchiLogin, { type XingchiLoginHandle } from "./XingchiLogin";
import MinimaxLogin, { type MinimaxLoginHandle } from "./MinimaxLogin";
import { ackZeppSteps, ZeppSteps, zeppStepsAcked, type ZeppChecks } from "../../ZeppSteps";

import { TimeEditor } from "../../TimePicker";
import TaskSchedulePreview from "./TaskSchedulePreview";
import { parseTimes } from "../../timeEditor";
import RandomDelay from "../../RandomDelay";
import { defaultStepSettings, formatRange, stepModeLabel, stepSettingsOf, type StepSettings } from "../../zeppPlan";
import { STEP_PRESETS, matchPreset, staggerTimes, stepErrors } from "../../zeppPresets";
import NumberField from "../../NumberField";
import ZeppFields from "../../TaskCard/ZeppFields";
import WeekdayPicker from "../../WeekdayPicker";
import "./TaskCreateModal.css";

export interface TaskCreatePlan {
  name?: string;
  schedule: Schedule;
  /** 仅新建刷步任务使用：界面多选的账号 ID，保存时按账号拆成 N 条任务 */
  account_ids?: string[];
  /** 新建刷步任务时一次带上的步数设置（含错峰 stagger_mins）；不传走后端默认 */
  zepp?: StepSettings;
}

export interface TaskCreatePreset {
  kind: TaskKind;
  dailySite?: DailySite;
}

interface Props {
  /** 全部 Zepp Life 账号：刷步任务按账号绑定，多选时每个账号生成一条任务 */
  accounts?: Account[];
  tasks: TaskConfig[];
  templates: SiteTemplate[];
  onTemplates: (list: SiteTemplate[]) => void;
  newCheckin: NewCheckin | null;
  onNewCheckin: (value: NewCheckin | null) => void;
  onAddTask: (kind: TaskKind, target?: string, binding?: DailyBinding, plan?: TaskCreatePlan) => Promise<string | undefined>;
  /** 重新拉配置：WorkBuddy 登录在弹窗内部直接落盘，不走 onAddTask */
  onReload: () => Promise<void>;
  onCreateCheckin: (plan?: TaskCreatePlan) => Promise<void>;
  onClose: () => void;
  onNotify: Notify;
  checkinForm: React.RefObject<HTMLFormElement | null>;
  preset?: TaskCreatePreset | null;
  /** 多账号批量创建与错峰权限（方案 §3.2）：当前档位不允许时为 false；未提供按允许处理 */
  batchCreate?: boolean;
  /** 「升级会员」：就地弹出会员升级弹框（不改当前筛选、草稿保留） */
  onUpgrade?: () => void;
  /** 会员升级弹框正开着：暂停本弹窗的 Esc 关闭，避免一次关掉两层 */
  upgrading?: boolean;
}

/** 模板健康度提示：只有 `pending` 以上才说话，已验证的站点不需要解释 */
function statusHint(t: SiteTemplate): string | null {
  switch (t.status) {
    case "broken":
      return `「${t.label}」的签到模板已失效，相关任务会被暂停，等模板更新。`;
    case "stale":
      return `「${t.label}」有一段时间没有成功记录，站点可能已经改版。`;
    case "pending":
      return t.id === "agentrouter.daily-login"
        ? `「${t.label}」的签到方式待验证。绑定后按计划自动重登并核对到账流水。`
        : `「${t.label}」的签到方式待验证。先在任务卡单独执行，重启 TimerBox 后在另一天再执行一次。`;
    default:
      return null;
  }
}

const icons = { "zepp-step": Footprints, "site-checkin": KeyRound, "daily-checkin": CalendarCheck, "manual-checkin": Bell };
const days = [0, 1, 2, 3, 4, 5, 6];

function initialDraft(kind: TaskKind) {
  return {
    name: "",
    text: kind === "zepp-step" ? "08:30 12:39 22:49" : "09:00",
    weekdays: days,
    jitter: kind === "zepp-step" || kind === "site-checkin" ? 10 : 0,
  };
}

// 等展开内容完成布局再滚动，否则短表单还没有可滚动的距离。
function reveal(button: HTMLElement) {
  requestAnimationFrame(() => button.scrollIntoView?.({ block: "start" }));
}

function stepTarget(s: StepSettings) {
  switch (s.step_mode) {
    case "range": return formatRange(s.min_step, s.max_step);
    case "fixed": return formatRange(s.fixed_step, s.fixed_step);
    case "segments": return s.segments.length + " 个时段";
    case "incremental": return s.daily_goal ? "目标 " + formatRange(s.daily_goal, s.daily_goal) : "+" + formatRange(s.inc_min, s.inc_max);
  }
}

export default function TaskCreateModal({
  tasks, accounts = [], templates, onTemplates, newCheckin, onNewCheckin,
  onAddTask, onReload, onCreateCheckin, onClose, onNotify, checkinForm, preset,
  batchCreate = true,
  onUpgrade,
  upgrading = false,
}: Props) {
  const [kind, setKind] = useState<TaskKind>(newCheckin ? "site-checkin" : preset?.kind ?? "zepp-step");
  const [drafts, setDrafts] = useState<Partial<Record<TaskKind, ReturnType<typeof initialDraft>>>>({});
  const [advanced, setAdvanced] = useState(false);
  const [custom, setCustom] = useState(false);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [manualSite, setManualSite] = useState(candidates[0].id);
  const [dailySite, setDailySite] = useState<DailySite>(preset?.dailySite ?? "workbuddy");
  const [showDailySitePicker, setShowDailySitePicker] = useState(!preset?.dailySite);
  const claim = dailySite === "agentrouter-claim";
  const agent = claim || dailySite === "agentrouter";
  // 这几家的登录接口没开人机验证，用户只填账号密码就够了，不用去找访问令牌
  const passwordSite = PASSWORD_SITES.includes(dailySite);
  // 星驰是 sub2api：没有长期访问令牌，登录又挂着人机验证，只能应用内开授权窗口
  // 让用户登录一次，再由程序自己取回续期令牌（与 WorkBuddy 同构的登录流程）。
  const xingchi = dailySite === "xingchi";
  // MiniMax Code 走官方 OAuth 设备授权：浏览器打开确认页确认授权码，后端轮询换令牌
  const minimax = dailySite === "minimax";
  const [strategy, setStrategy] = useState<LoginStrategy>("token");
  // WorkBuddy 两版共用登录流程，只是平台标识与计费域名不同
  const workbuddy = dailySite === "workbuddy" || dailySite === "workbuddy-ai";
  const workbuddySite = dailySite === "workbuddy-ai" ? "workbuddy-ai" : "workbuddy";
  const [target, setTarget] = useState("");
  const [alias, setAlias] = useState("");
  const [busy, setBusy] = useState(false);
  // 登录面板正在等待浏览器登录 / 保存：底部主按钮随之停住
  const [wbBusy, setWbBusy] = useState(false);
  const wbRef = useRef<WorkbuddyLoginHandle>(null);
  const xcRef = useRef<XingchiLoginHandle>(null);
  const mmRef = useRef<MinimaxLoginHandle>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const enabledZepp = accounts.filter((a) => a.enabled);
  // 只有一个启用账号时默认勾上；多个账号默认不选，由用户明确挑要给谁建任务
  const [picked, setPicked] = useState<string[]>(() =>
    enabledZepp.length === 1 ? [enabledZepp[0].id] : [],
  );
  const [zeppGuide, setZeppGuide] = useState(false);
  const [firstSetup] = useState(() => !zeppStepsAcked());
  const [zeppChecks, setZeppChecks] = useState<ZeppChecks>([false, false]);
  // 多账号批量创建与错峰是 Plus 及以上权益（方案 §3.2）：不允许时同时只能勾一个账号
  const batchBlocked = !batchCreate && picked.length >= 1;
  function togglePicked(id: string) {
    setPicked((prev) => {
      if (prev.includes(id)) return prev.filter((x) => x !== id);
      if (!batchCreate) {
        // 单账号权益：换选而不是累加，避免误以为能一次建多条
        return [id];
      }
      return [...prev, id];
    });
  }
  // 新建刷步任务的步数设置：一次带参，保存时写进每个账号拆出的任务
  const [step, setStep] = useState<StepSettings>(() => defaultStepSettings());
  const currentStep = stepSettingsOf(step as unknown as Record<string, unknown>);

  const [confirmLeave, setConfirmLeave] = useState(false);
  const [, setFormRevision] = useState(0);
  // Only credentials are uncontrolled. Expanding advanced options must not count as editing.
  const formSignature = () => JSON.stringify(Array.from(cardRef.current?.querySelectorAll<HTMLInputElement>('input[name="login"], input[name="password"], input[name="access"], input[name="accountId"]') ?? [])
    .map((field) => [field.name, field.type === "password" ? field.value.length > 0 : field.value]));
  const signature = () => JSON.stringify({ kind, drafts: Object.keys(KIND_LABEL).map((key) => drafts[key as TaskKind] ?? initialDraft(key as TaskKind)), manualSite, dailySite, strategy, target, alias, picked, newCheckin, step: kind === "zepp-step" ? step : null, fields: formSignature() });
  const initialState = useRef<string | null>(null);
  useLayoutEffect(() => { initialState.current = signature(); }, []);
  const isDirty = () => initialState.current !== null && signature() !== initialState.current;
  function requestClose() {
    if (busy) return;
    if (isDirty()) setConfirmLeave(true);
    else onClose();
  }
  useModalFocus(cardRef, requestClose, busy, !confirmLeave && !upgrading);
  useEffect(() => {
    const guard = (event: BeforeUnloadEvent) => {
      if (!isDirty()) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", guard);
    return () => window.removeEventListener("beforeunload", guard);
  });

  const draft = drafts[kind] ?? initialDraft(kind);
  function edit(patch: Partial<typeof draft>) {
    setDrafts({ ...drafts, [kind]: { ...draft, ...patch } });
  }
  const { times } = parseTimes(draft.text);
  const schedule = { times, weekdays: draft.weekdays, jitter_mins: draft.jitter };
  const dailyTasks = tasks.filter(
    (t) => (t.kind === "daily-checkin" || t.kind === "manual-checkin") && t.site === dailySite,
  );
  const current = kind === "daily-checkin" ? dailyTasks.find((t) => t.id === target) : undefined;
  const selected = candidates.find((s) => s.id === manualSite)!;
  const binding = !!newCheckin?.task;
  const creating = !binding && !current;
  const zepp = kind === "zepp-step";
  const presetId = zepp ? matchPreset(currentStep) : null;
  const stepPreset = STEP_PRESETS.find((item) => item.id === presetId);
  // 跨午夜的错峰时点会被跳过，次数按实际生成的各账号时间表统计。
  const runs = zepp ? picked.reduce((sum, _, i) => sum + staggerTimes(times, i, currentStep.stagger_mins).length, 0) : 0;
  const loginSite = workbuddy || xingchi || minimax;
  const compactLogin = kind === "daily-checkin" && loginSite && creating;
  const stepProblem = kind === "zepp-step" ? stepErrors(currentStep)[0] ?? null : null;
  const blocked = busy || wbBusy || current?.cloud || (creating && !times.length) ||
    (kind === "zepp-step" && picked.length === 0) ||
    (kind === "zepp-step" && stepProblem !== null) ||
    (kind === "site-checkin" && !templates.some((t) => t.id === newCheckin?.template && t.methods.length));
  /** 主按钮为什么点不了：直接写在按钮旁边，用户不用猜 */
  const blockedReason = busy || wbBusy ? null
    : zepp && !enabledZepp.length ? "请先添加并启用 Zepp Life 账号"
    : zepp && picked.length === 0 ? "请至少选择一个执行账号"
    : stepProblem ? stepProblem
    : kind === "site-checkin" && !templates.some((t) => t.id === newCheckin?.template && t.methods.length) ? "当前没有可用的签到模板"
    : creating && !times.length ? "请填写有效的执行时间"
    : null;

  function choose(next: TaskKind) {
    if (next === kind) return;
    if (next === "site-checkin") {
      // 现有入口在模板还没加载时会发起重试。
      if (!templates.length) {
        void onAddTask(next);
        return;
      }
      const first = templates[0];
      onNewCheckin({ template: first.id, method: first.methods[0]?.id ?? "" });
    } else onNewCheckin(null);
    setAdvanced(false);
    setCustom(false);
    setZeppGuide(false);
    if (bodyRef.current) bodyRef.current.scrollTop = 0;
    setKind(next);
    setTarget("");
  }

  async function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (blocked) return;
    // 一键登录平台的授权由登录面板完成：底部主按钮就是登录入口，点了直接打开登录流程并等待结果。
    if (kind === "daily-checkin" && loginSite) {
      if (current?.cloud) {
        onNotify("请先将此账号切回本机再更新授权", "error");
        return;
      }
      if (xingchi) xcRef.current?.start();
      else if (minimax) mmRef.current?.start();
      else wbRef.current?.start();
      return;
    }
    const plan: TaskCreatePlan = {
      name: draft.name.trim() || undefined,
      schedule,
      ...(kind === "zepp-step" ? { account_ids: picked, zepp: currentStep } : {}),
    };
    const form = event.currentTarget;
    setBusy(true);
    try {
      if (kind === "site-checkin") {
        if (binding) await onCreateCheckin();
        else await onCreateCheckin(plan);
      } else if (kind === "daily-checkin") {
        const fields = new FormData(form);
        if (passwordSite) {
          // 账号密码直连：不经过「访问令牌」这个字段，登录与换令牌都在后端完成。
          const login = String(fields.get("login") ?? "").trim();
          const password = String(fields.get("password") ?? "");
          const passwordField = form.elements.namedItem("password") as HTMLInputElement | null;
          if (passwordField) passwordField.value = "";
          if (!login) return onNotify("请填写账号", "error");
          if (!password) return onNotify("请填写密码", "error");
          await api.bindDailyLogin({ site: dailySite, alias, target: current?.id, login, password, strategy }, current ? undefined : plan);
          // 命令内部已落盘，这里只刷新列表
          await onReload();
          onNotify(strategy === "password" ? "账号已保存，执行前会自动登录" : "账号已保存，密码不会留在本机");
          onClose();
          return;
        }
        const token = String(fields.get("access") ?? "").trim();
        (form.elements.namedItem("access") as HTMLInputElement).value = "";
        const passwordField = form.elements.namedItem("password") as HTMLInputElement | null;
        if (passwordField) passwordField.value = "";
        if (!token) return onNotify("请填写访问令牌", "error");
        const auth = { site: dailySite, alias: String(fields.get("alias") ?? "").trim(), target: current?.id, token,
          ...(claim && { password: String(fields.get("password") ?? "") }),
          ...(agent && { accountId: String(fields.get("accountId") ?? "").trim() }) };
        if (current) await onAddTask(kind, undefined, auth);
        else await onAddTask(kind, undefined, auth, plan);
      } else {
        const id = await onAddTask(kind, kind === "manual-checkin" ? manualSite : undefined, undefined, plan);
        // 首次创建成功后不再强调准备步骤。
        if (id && kind === "zepp-step") ackZeppSteps();
      }
    } catch (e) {
      onNotify(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  }

  const action = {
    "zepp-step": picked.length > 1 ? `创建 ${picked.length} 条任务` : "创建任务",
    "manual-checkin": "创建提醒",
    "site-checkin": binding ? "绑定账号" : "绑定账号并创建",
    "daily-checkin": workbuddy
      ? wbBusy ? "正在登录…" : current ? "重新登录并更新" : "登录 WorkBuddy"
      : xingchi
        ? wbBusy ? "正在登录…" : current ? "重新登录并更新" : "登录星驰"
        : minimax
          ? wbBusy ? "正在登录…" : current ? "重新登录并更新" : "登录 MiniMax Code"
          : current?.kind === "manual-checkin" ? "验证并升级提醒" : current ? "验证并更新授权" : "验证并创建任务",
  }[kind];

  // 计划页入场动画的 transform 会让 fixed 遮罩跟着列表滚动并被裁掉。
  return createPortal(
    <>
    <div className="modal-overlay create-overlay" onClick={requestClose}>
      <div className={creating ? "modal-card create-card" : "modal-card create-card is-binding"} ref={cardRef} role="dialog" aria-modal="true"
        aria-labelledby="task-create-title" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <div className="modal-head">
          <h2 id="task-create-title">{binding ? "绑定站点账号" : "新建任务"}</h2>
          {creating && <span className="create-local" title="新任务默认在本机执行，支持云端的任务可在创建后切换。"><Monitor size={15} aria-hidden="true" />本地执行</span>}
          <button type="button" className="icon-btn" onClick={requestClose} disabled={busy} aria-label="关闭">
            <X size={18} aria-hidden="true" />
          </button>
        </div>
        <form ref={checkinForm} className={binding ? "create-form checkin-form" : "create-form"} onSubmit={submit} onChangeCapture={() => setFormRevision((revision) => revision + 1)}>
          {!binding && (
            <div className="create-types" role="group" aria-label="任务类型">
              {(Object.keys(KIND_LABEL) as TaskKind[]).map((key) => {
                const Icon = icons[key];
                return (
                  <button key={key} type="button" disabled={busy} aria-pressed={kind === key} onClick={() => choose(key)}>
                    <Icon size={17} aria-hidden="true" />{KIND_LABEL[key]}
                  </button>
                );
              })}
            </div>
          )}
          <div className="create-layout">
          <div className="modal-body" ref={bodyRef}>
            <fieldset disabled={busy}>
              {kind === "zepp-step" && (enabledZepp.length === 0 ? (
                <p className="hint">还没有启用的 Zepp Life 账号。请先到「账号」页添加并启用账号，再回来创建刷步任务。</p>
              ) : (
                <section className="create-accounts">
                  <div className="create-line">
                    <h3>执行账号{enabledZepp.length > 1 && <small>{batchCreate ? "可多选" : "单选"}</small>}</h3>
                    <button type="button" className="create-link zepp-guide-toggle" aria-expanded={zeppGuide}
                      onClick={() => setZeppGuide(!zeppGuide)}>
                      <CircleHelp size={14} aria-hidden="true" />{firstSetup ? "首次刷步前准备" : "刷步前准备"}
                    </button>
                  </div>
                  <div className="account-picks" role="group" aria-label="执行账号">
                    {enabledZepp.map((account) => (
                      <label key={account.id} className="account-pick">
                        <input
                          type="checkbox"
                          checked={picked.includes(account.id)}
                          disabled={batchBlocked && !picked.includes(account.id)}
                          onChange={() => togglePicked(account.id)}
                        />
                        <span>{maskUser(account.user)}</span>
                      </label>
                    ))}
                  </div>
                  {!batchCreate && enabledZepp.length > 1 && (
                    <p className="hint create-batch-gate" role="note">
                      多账号批量创建与错峰需要 Plus 或更高档位；当前一次只能为一个账号创建任务。
                      {onUpgrade && (
                        <button type="button" className="secondary-link" onClick={onUpgrade}>升级会员</button>
                      )}
                    </p>
                  )}
                  {zeppGuide && <>
                    <ZeppSteps checks={zeppChecks} onCheck={setZeppChecks} compact />
                    <p className="hint">步数写入成功但微信没收到？多半是第 2 步没做。</p>
                  </>}
                </section>
              ))}
              {kind === "daily-checkin" && <div className="checkin-form">
                <div className="field create-platform"><span>签到平台</span>
                  {showDailySitePicker ? <span className="site-select">
                    {siteBrand(dailySite) && <SiteLogo brand={siteBrand(dailySite)!} size="sm" />}
                    <select value={dailySite} onChange={(e) => { setDailySite(e.target.value as DailySite); setTarget(""); }}>
                      <option value="workbuddy">WorkBuddy</option>
                      <option value="workbuddy-ai">WorkBuddy 国际版</option>
                      <option value="xingchi">星驰 API</option>
                      <option value="minimax">MiniMax Code</option>
                      <option value="modelscope">魔搭 ModelScope</option>
                      <option value="agentrouter-claim">AgentRouter · 自动领取</option>
                      <option value="agentrouter">AgentRouter · 只核验到账</option>
                    </select>
                  </span> : <div className="site-select">
                    {siteBrand(dailySite) && <SiteLogo brand={siteBrand(dailySite)!} size="sm" />}
                    <strong>{({ workbuddy: "WorkBuddy", "workbuddy-ai": "WorkBuddy 国际版", xingchi: "星驰 API", minimax: "MiniMax Code", modelscope: "魔搭 ModelScope", "agentrouter-claim": "AgentRouter · 自动领取", agentrouter: "AgentRouter · 只核验" } satisfies Record<DailySite, string>)[dailySite]}</strong>
                    <button type="button" className="secondary-link" onClick={() => setShowDailySitePicker(true)}>更换平台</button>
                  </div>}
                </div>
                {(dailyTasks.length > 0 || !compactLogin) && (
                  <label className="field"><span>账号任务</span>
                    <select value={current?.id ?? ""} onChange={(e) => setTarget(e.target.value)}>
                      <option value="">添加新账号</option>
                      {dailyTasks.map((t) => <option key={t.id} value={t.id}>{t.name} · {t.kind === "manual-checkin" ? "升级提醒" : "更新授权"}</option>)}
                    </select>
                  </label>
                )}
                {current?.cloud ? <p className="hint">{agent ? "请先将此账号切回本机再更新授权。切回后当前版本无法再次开启云端执行。" : "请先将此账号切回本机，更新授权后再切回云端。"}</p> : <>
                  {current?.kind !== "daily-checkin" && !compactLogin && <label className="field"><span>账号昵称</span>
                    <input key={dailySite + target} name="alias" placeholder="例如 主号" required maxLength={24}
                      value={alias} onChange={(event) => setAlias(event.target.value)} />
                  </label>}
                  {/* WorkBuddy 用官方登录流程：用户不需要知道「访问令牌」是什么，*/
                  /* 计费接口还必须有 uid 与 domain，手填一个令牌根本拿不到 */}
                  {workbuddy ? <WorkbuddyLogin
                    ref={wbRef}
                    showTrigger={false}
                    site={workbuddySite}
                    alias={alias}
                    target={target || undefined}
                    plan={creating ? { name: draft.name.trim() || undefined, schedule } : undefined}
                    notify={onNotify}
                    onBusy={setWbBusy}
                    onDone={() => {
                      // 凭据与任务已在命令内部落盘，这里只负责刷新列表并收尾
                      void onReload()
                        .then(() => {
                          onNotify("WorkBuddy 账号已保存，后续会自动续期");
                          onClose();
                        })
                        .catch((error) => {
                          onNotify(error instanceof Error ? error.message : String(error), "error");
                        });
                    }}
                  /> : passwordSite ? <>
                    {/* 账号密码直连：这几家的登录接口没有开人机验证，
                        后端登录一次就能换到长期凭据，用户不必去找「访问令牌」 */}
                    <label className="field"><span>站点账号</span>
                      <input key={dailySite + target} name="login" required autoComplete="username" maxLength={128}
                        placeholder="邮箱或用户名" />
                    </label>
                    <label className="field"><span>站点密码</span>
                      <input key={"pw" + target} name="password" type="password" required autoComplete="current-password" maxLength={512} />
                    </label>
                    <div className="field">
                      <span>授权方式</span>
                      <div className="choice-cards" role="radiogroup" aria-label="授权方式">
                        <label className="choice-card">
                          <input type="radio" name="strategy" value="token" checked={strategy === "token"}
                            onChange={() => setStrategy("token")} />
                          <span><strong>换长期令牌</strong><small>推荐 · 密码不留存</small></span>
                        </label>
                        <label className="choice-card">
                          <input type="radio" name="strategy" value="password" checked={strategy === "password"}
                            onChange={() => setStrategy("password")} />
                          <span><strong>保存密码</strong><small>每次执行前登录</small></span>
                        </label>
                      </div>
                    </div>
                    <p className="hint">{strategy === "token"
                      ? "登录一次换一个可吊销的长期令牌，密码用完即弃，本机和云端都不保存密码。"
                      : "账号密码会加密保存在本机（云端执行时加密存储），每次执行前登录一次。适合站点不提供长期令牌的情况。"}
                      {claim ? "领取时会核对流水，未到账才自动登录。" : "只读取余额与今日签到流水，不领取。"}</p>
                  </> : xingchi ? <XingchiLogin
                    ref={xcRef}
                    showTrigger={false}
                    alias={alias}
                    target={target || undefined}
                    plan={creating ? { name: draft.name.trim() || undefined, schedule } : undefined}
                    notify={onNotify}
                    onBusy={setWbBusy}
                    onDone={() => {
                      // 凭据与任务已在命令内部落盘，这里只负责刷新列表并收尾
                      void onReload()
                        .then(() => {
                          onNotify("星驰账号已保存，后续会自动续期");
                          onClose();
                        })
                        .catch((error) => {
                          onNotify(error instanceof Error ? error.message : String(error), "error");
                        });
                    }}
                  /> : minimax ? <MinimaxLogin
                    ref={mmRef}
                    showTrigger={false}
                    alias={alias}
                    target={target || undefined}
                    plan={creating ? { name: draft.name.trim() || undefined, schedule } : undefined}
                    notify={onNotify}
                    onBusy={setWbBusy}
                    onDone={() => {
                      // 凭据与任务已在命令内部落盘，这里只负责刷新列表并收尾
                      void onReload()
                        .then(() => {
                          onNotify("MiniMax Code 账号已保存，后续会自动续期");
                          onClose();
                        })
                        .catch((error) => {
                          onNotify(error instanceof Error ? error.message : String(error), "error");
                        });
                    }}
                  /> : <>
                    <label className="field"><span>{agent ? "个人访问令牌" : dailySite === "modelscope" ? "魔搭访问令牌" : "星驰面板访问令牌"}</span>
                      <input key={dailySite + target} name="access" type="password" required autoComplete="off" maxLength={4096} />
                    </label>
                    {claim ? <>
                      <label className="field"><span>AgentRouter 站内密码</span>
                        <input key={target} name="password" type="password" required autoComplete="off" maxLength={512} />
                      </label>
                      <p className="hint">先核对流水，未到账时自动登录领取。凭据保存在本机。</p>
                    </> : <p className="hint">{dailySite === "agentrouter" ? "仅查询本人账号的余额与今日签到流水，不登录、不领取。需要站点允许查询个人流水的访问令牌，不能使用模型密钥。" : dailySite === "modelscope" ? <>粘贴从魔搭控制台生成的 ms- 访问令牌（也可贴整段 Cookie）。<button type="button" className="secondary-link" onClick={() => void openUrl("https://www.modelscope.cn/my/myaccesstoken").catch(() => onNotify("无法打开浏览器，请手动访问 https://www.modelscope.cn/my/myaccesstoken", "error"))}>去魔搭创建访问令牌</button></> : "仅使用本人获准用于签到的令牌。"}先只读验证，加密保存在本机。{agent ? "新任务仅在本机执行。" : "切换云端时才会上传，"}过期需重新授权。</p>}
                  </>}
                </>}
              </div>}
              {kind === "manual-checkin" && <div className="checkin-form">
                <label className="field create-platform"><span>提醒目标</span>
                  <span className="site-select">
                    {siteBrand(manualSite) && <SiteLogo brand={siteBrand(manualSite)!} size="sm" />}
                    <select value={manualSite} onChange={(event) => setManualSite(event.target.value)}>
                      {candidates.map((s) => <option key={s.id} value={s.id}>{s.label}</option>)}
                    </select>
                  </span>
                </label>
                <p className="hint">{selected.origin} · 需自行签到并确认，暂不自动领取。{selected.note}</p>
              </div>}
              {newCheckin && (
                <CheckinForm templates={templates} value={newCheckin} onChange={onNewCheckin}
                  onTemplates={onTemplates} hint={statusHint} notify={onNotify} />
              )}
              {zepp && enabledZepp.length > 0 && (
                <section className="create-zepp">
                  <div className="create-line">
                    <h3>步数目标</h3>
                    <button type="button" className="create-link" aria-expanded={custom}
                      onClick={(event) => {
                        setCustom(!custom);
                        if (!custom) reveal(event.currentTarget);
                      }}>
                      <SlidersHorizontal size={14} aria-hidden="true" />{custom ? "收起参数" : "自定义"}
                    </button>
                  </div>
                  <label className="create-target">
                    <ChartNoAxesColumnIncreasing size={20} aria-hidden="true" />
                    <b>{stepPreset?.label ?? stepModeLabel(currentStep.step_mode)}</b>
                    <span>{stepTarget(currentStep)}</span><ChevronDown size={16} aria-hidden="true" />
                    <select aria-label="步数预设" value={presetId ?? "custom"} onChange={(event) => {
                      const choice = STEP_PRESETS.find((item) => item.id === event.target.value);
                      setStep(choice ? { ...currentStep, ...choice.patch } : defaultStepSettings());
                    }}>
                      {!stepPreset && <option value="custom" disabled>{stepModeLabel(currentStep.step_mode)} · {stepTarget(currentStep)}</option>}
                      <option value="default">恢复默认步数设置</option>
                      {STEP_PRESETS.map((item) => <option key={item.id} value={item.id}>{item.label} · {item.desc}</option>)}
                    </select>
                  </label>
                  {custom && <ZeppFields
                    spec={{ ...currentStep, kind: "zepp-step", account_id: "" }}
                    schedule={schedule}
                    onChange={(patch) => setStep((prev) => ({ ...prev, ...(patch as Partial<StepSettings>) }))}
                    onCommit={() => {}}
                  />}
                </section>
              )}
              {creating && <>
                <section className="create-time">
                  <TimeEditor key={kind} compact required value={draft.text} onInput={(text) => edit({ text })}
                    onChange={(values) => edit({ text: values.join(" ") })} />
                </section>
                <section className="create-extras">
                  <button className="create-advanced" type="button" aria-expanded={advanced} onClick={(event) => {
                    setAdvanced(!advanced);
                    if (!advanced) reveal(event.currentTarget);
                  }}>
                    <Settings2 size={17} aria-hidden="true" />更多设置
                    <small>{compactLogin && "账号昵称、"}{draft.name.trim() || "任务名称"}、重复星期、随机延迟{zepp && picked.length > 1 && "、错峰"}</small>
                    {advanced ? <ChevronDown size={17} /> : <ChevronRight size={17} />}
                  </button>
                  {advanced && <div className="create-rules">
                    {compactLogin && <label className="field"><span>账号昵称</span>
                      <input key={dailySite + target} name="alias" placeholder="默认跟随账号，可留空" maxLength={24}
                        value={alias} onChange={(event) => setAlias(event.target.value)} />
                    </label>}
                    <label className="field create-name"><span>任务名称</span>
                      <input maxLength={100} value={draft.name} placeholder="留空自动命名" onChange={(event) => edit({ name: event.target.value })} />
                    </label>
                    <div className="field"><span>重复星期</span>
                      <WeekdayPicker value={draft.weekdays} onChange={(weekdays) => edit({ weekdays })} />
                    </div>
                    <div className="field"><span>随机延迟</span>
                      <RandomDelay value={draft.jitter} onChange={(jitter) => edit({ jitter })} />
                    </div>
                    {kind === "zepp-step" && picked.length > 1 && (
                      <div className="field">
                        <span>多账号错峰（每个账号顺延的分钟数，0 = 同时）</span>
                        <NumberField
                          label="多账号错峰分钟数" unit="分钟" min={0} max={15}
                          value={currentStep.stagger_mins}
                          onChange={(stagger_mins) => setStep((prev) => ({ ...prev, stagger_mins }))}
                        />
                        {picked.slice(0, 3).map((id, i) => (
                          <p className="hint" key={id}>
                            {maskUser(enabledZepp.find((account) => account.id === id)?.user ?? "")} · {staggerTimes(times, i, currentStep.stagger_mins).join(" / ") || "—"}
                          </p>
                        ))}
                      </div>
                    )}
                  </div>}
                </section>
              </>}
            </fieldset>
          </div>
          {creating && <TaskSchedulePreview schedule={schedule} kind={kind} dailySite={dailySite}
            step={zepp ? currentStep : undefined} count={picked.length} error={stepProblem} />}
          </div>
          <div className="create-actions">
            {blockedReason ? (
              <span className="hint create-block-reason" role="status"><CircleAlert size={16} aria-hidden="true" />{blockedReason}</span>
            ) : !creating ? (
              <span className="hint">保留原任务的时间和启用状态</span>
            ) : zepp ? (
              <span className="hint create-quota" role="status">将创建 {picked.length} 条任务，{draft.weekdays.length === 7 ? "每天" : "每个执行日"}共 {runs} 次计划执行</span>
            ) : (
              <span className="hint">{compactLogin ? "登录成功后自动保存账号并创建任务" : kind === "manual-checkin" ? "仅提醒，不会自动领取" : "验证成功后创建任务"}</span>
            )}
            <button type="button" className="create-cancel" onClick={requestClose} disabled={busy}>取消</button>
            <button type="submit" className="btn btn-primary" disabled={blocked} title={blockedReason ?? undefined}>
              {busy ? kind === "daily-checkin" ? "正在验证…" : kind === "site-checkin" ? "正在开始绑定…" : "正在创建…" : action}
            </button>
          </div>
        </form>
      </div>
    </div>
    {confirmLeave && <BaseDialog className="task-unsaved-dialog" aria-label="尚有未保存的新任务" onDismiss={() => setConfirmLeave(false)}>
      <h2>尚有未保存的新任务</h2>
      <p>关闭后，已填写的内容将被清除。</p>
      <div className="modal-actions">
        <button type="button" className="btn btn-ghost" onClick={onClose}>放弃创建</button>
        <button type="button" className="btn btn-primary" onClick={() => setConfirmLeave(false)}>继续编辑</button>
      </div>
    </BaseDialog>}
    </>,
    document.querySelector(".app") ?? document.body,
  );
}
