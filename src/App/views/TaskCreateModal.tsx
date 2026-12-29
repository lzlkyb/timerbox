import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { taskSaved } from "../../TaskEditor/EditorYue";
import { createPortal } from "react-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import candidates from "../../../src-tauri/assets/sites/签到候选.json";
import {
  Bell,
  Cloud,
  CalendarDays,
  UserRound,
  ChevronDown,
  ChevronRight,
  CircleHelp,
  CircleAlert,
  Settings2,
  ArrowLeft,
  ArrowRight,
  Footprints,
  Monitor,
  X,
} from "lucide-react";
import {
  type RunRecord,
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
import CheckinForm, { AddCheckinSite } from "./CheckinForm";
import { CreateSitePicker, dailyPlatforms, SiteButton } from "./CreateSitePicker";
import { hostOf } from "../../checkin";
import WorkbuddyLogin, { type WorkbuddyLoginHandle } from "./WorkbuddyLogin";
import XingchiLogin, { type XingchiLoginHandle } from "./XingchiLogin";
import MinimaxLogin, { type MinimaxLoginHandle } from "./MinimaxLogin";
import { ackZeppSteps, ZeppSteps, zeppStepsAcked, type ZeppChecks } from "../../ZeppSteps";

import { Logo, Catalog, type Choice } from "../../TaskEditor/Catalog";
import Times from "../../TaskEditor/Times";
import { trialBlocked, trialLabel } from "./TrialPanel";
import Preview, { useSchedule } from "../../TaskEditor/Preview";
import type { CloudCtl } from "../useCloud";
import CloudAccess from "./CloudAccess";
import "../../TaskEditor/editor.css";
import AddAccount from "../../TaskEditor/AddAccount";
import { parseTimes } from "../../timeEditor";
import RandomDelay from "../../RandomDelay";
import { defaultStepSettings, stepSettingsOf, type StepSettings } from "../../zeppPlan";
import { STEP_PRESETS, matchPreset, staggerTimes, stepErrors, stepWarnings } from "../../zeppPresets";
import NumberField from "../../NumberField";
import StepTarget, { stepTarget } from "../../TaskEditor/StepTarget";
import { focusEditorField, useEditorMotion, type EditorField } from "../../TaskEditor/editorMotion";
import ZeppFields from "../../TaskCard/ZeppFields";
import WeekdayPicker from "../../WeekdayPicker";
import "./TaskCreateModal.css";

export interface TaskCreatePlan {
  start_paused?: boolean;
  name?: string;
  schedule: Schedule;
  /** 仅新建刷步任务使用：界面多选的账号 ID，保存时按账号拆成 N 条任务 */
  account_ids?: string[];
  /** 新建刷步任务时一次带上的步数设置（含错峰 stagger_mins）；不传走后端默认 */
  zepp?: StepSettings;
}

export interface TaskCreatePreset {
  cloud?: boolean;
  copy?: TaskConfig;
  kind: TaskKind;
  dailySite?: DailySite;
  targetId?: string;
}

interface Props {
  logs: RunRecord[];
  cloud: CloudCtl;
  onFinishCloud: (ids: string[]) => Promise<void>;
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
        ? `「${t.label}」的签到方式待验证。请在绑定后核对实际到账流水。`
        : `「${t.label}」的签到方式待验证。先在任务卡单独执行，重启 TimerBox 后在另一天再执行一次。`;
    default:
      return null;
  }
}

const days = [0, 1, 2, 3, 4, 5, 6];

function initialDraft(kind: TaskKind) {
  return {
    name: "",
    text: kind === "zepp-step" ? "08:30 12:39 22:49" : "09:00",
    weekdays: days,
    jitter: kind === "zepp-step" || kind === "site-checkin" ? 10 : 0,
  };
}

const titles = {
  account: "添加运动账号",
  custom: "自定义步数",
  guide: "刷步前准备",
  more: "更多设置",
  daily: "选择签到平台",
  manual: "选择提醒目标",
  site: "选择签到站点",
  add: "添加其它站点",
};
type Page = keyof typeof titles;

export default function TaskCreateModal({
  tasks,
  logs,
  cloud,
  onFinishCloud,
  accounts = [],
  templates,
  onTemplates,
  newCheckin,
  onNewCheckin,
  onAddTask,
  onReload,
  onCreateCheckin,
  onClose,
  onNotify,
  checkinForm,
  preset,
  batchCreate = true,
  onUpgrade,
  upgrading = false,
}: Props) {
  const copy = preset?.copy;
  const [catalog, setCatalog] = useState(!preset && !newCheckin);
  const [remote, setRemote] = useState(!!preset?.cloud);
  const trial = cloud.dashboard?.membership?.trial;
  const [connect, setConnect] = useState(false);
  const [confirmCloud, setConfirmCloud] = useState(false);
  const [issue, setIssue] = useState("");
  const [kind, setKind] = useState<TaskKind>(newCheckin ? "site-checkin" : (preset?.kind ?? "zepp-step"));
  const [drafts, setDrafts] = useState<Partial<Record<TaskKind, ReturnType<typeof initialDraft>>>>(
    copy
      ? {
          [copy.kind]: {
            name: (copy.name + " 副本").slice(0, 100),
            text: copy.schedule.times.join(" "),
            weekdays: copy.schedule.weekdays,
            jitter: copy.schedule.jitter_mins,
          },
        }
      : {},
  );
  const [page, setPage] = useState<Page | null>(null);
  const [preview, setPreview] = useState(false);

  const bodyRef = useRef<HTMLDivElement>(null);
  const catalogTrigger = useRef<{ value: string; kind?: string; recent: boolean } | null>(null);
  const pageTrigger = useRef<HTMLElement | null>(null);
  const previewTrigger = useRef<HTMLButtonElement>(null);
  const issueRef = useRef<HTMLElement>(null);
  const [manualSite, setManualSite] = useState(copy?.kind === "manual-checkin" ? copy.site : candidates[0].id);
  const [dailySite, setDailySite] = useState<DailySite>(preset?.dailySite ?? "workbuddy");
  const [platformName, method] = dailyPlatforms[dailySite];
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
  const [target, setTarget] = useState(preset?.targetId ?? "");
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
  const [picked, setPicked] = useState<string[]>(() => (!copy && enabledZepp.length === 1 ? [enabledZepp[0].id] : []));
  const [firstSetup] = useState(() => !zeppStepsAcked());
  const [zeppChecks, setZeppChecks] = useState<ZeppChecks>([false, false]);
  // 多账号批量创建与错峰是 Plus 及以上权益（方案 §3.2）：不允许时同时只能勾一个账号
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
  const [currentStep, setStep] = useState(() =>
    copy?.kind === "zepp-step" ? { ...stepSettingsOf({ ...copy }), device_id: "" } : defaultStepSettings(),
  );
  function updateStep(patch: Partial<StepSettings>) {
    setStep((prev) => ({ ...prev, ...patch }));
  }

  const [back, setBack] = useState(false);
  const [confirmLeave, setConfirmLeave] = useState(false);
  const [siteDraft, setSiteDraft] = useState<NewCheckin | null>(null);
  // 密码和令牌只记录是否填写，切换设置子页不应触发离开确认。
  const formSignature = () =>
    JSON.stringify(
      Array.from(
        cardRef.current?.querySelectorAll<HTMLInputElement>(
          'input[name="login"], input[name="password"], input[name="access"], input[name="accountId"]',
        ) ?? [],
      ).map((field) => [field.name, field.type === "password" ? field.value.length > 0 : field.value]),
    );
  const signature = () =>
    JSON.stringify({
      kind,
      remote,
      drafts: Object.entries(drafts).filter(([key, v]) => JSON.stringify(v) !== JSON.stringify(initialDraft(key as TaskKind))),
      manualSite,
      dailySite,
      strategy,
      target,
      alias,
      picked,
      newCheckin,
      currentStep,
      fields: formSignature(),
    });
  const initialState = useRef<string | null>(null);
  const selectedOnce = useRef(!catalog);
  useLayoutEffect(() => {
    if (!catalog && !selectedOnce.current) {
      initialState.current = signature();
      selectedOnce.current = true;
    }
    if (initialState.current === null) initialState.current = signature();
  }, [catalog]);
  const isDirty = () => !catalog && initialState.current !== null && signature() !== initialState.current;
  function requestClose() {
    if (busy) return;
    setBack(false);
    if (isDirty()) setConfirmLeave(true);
    else onClose();
  }
  function navigate(next: Page | null) {
    if (next && !page && !catalog) {
      const origin = document.activeElement;
      pageTrigger.current = origin instanceof HTMLElement && cardRef.current?.contains(origin) ? origin : null;
    }
    setPage(next);
    setPreview(false);
    if (bodyRef.current) bodyRef.current.scrollTop = 0;
  }
  function togglePreview() {
    setPreview(!preview);
    previewTrigger.current?.focus();
  }
  useLayoutEffect(() => {
    const card = cardRef.current!;
    if (catalog) {
      // 目录会重建，同一软件可同时在最近使用和完整列表中出现。
      const trigger = catalogTrigger.current;
      const tile = trigger && Array.from(card.querySelectorAll<HTMLButtonElement>(".ed-tile")).find(
        (item) => item.value === trigger.value && item.dataset.kind === trigger.kind && !!item.closest(".recent") === trigger.recent,
      );
      (tile ?? card.querySelector<HTMLInputElement>(".ed-find input"))?.focus();
      catalogTrigger.current = null;
      return;
    }
    if (page) {
      bodyRef.current?.querySelector<HTMLButtonElement>(".create-back")?.focus();
      return;
    }
    const origin = pageTrigger.current;
    pageTrigger.current = null;
    // 页脚的更多设置在子页被替换，返回后需找到新挂载的按钮。
    const trigger = origin?.matches(".create-advanced") ? card.querySelector<HTMLElement>(".create-advanced") : origin;
    if (trigger?.isConnected && !trigger.matches(":disabled")) {
      trigger.focus();
      return;
    }
    const field = bodyRef.current?.querySelector<HTMLElement>(
      ".account-pick input, .create-daily input:enabled, .create-daily select:enabled, .create-selection, .create-web input:enabled",
    );
    (field ?? bodyRef.current?.querySelector<HTMLElement>("button:enabled, input:enabled, select:enabled") ?? card).focus();
  }, [catalog, page, kind]);
  const requestFocus = useEditorMotion(cardRef, catalog ? "catalog" : preview ? "preview" : page ? "settings" : "edit");
  useLayoutEffect(() => {
    // 核对云端名额时提交按钮已禁用，失败后让键盘用户直接读到原因。
    if (issue && !busy) focusEditorField(issueRef.current);
  }, [issue, busy]);
  useModalFocus(
    cardRef,
    () => {
      if (catalog) requestClose();
      else if (preview) togglePreview();
      else if (page) navigate(null);
      else requestClose();
    },
    busy,
    true,
    confirmLeave || upgrading || connect || confirmCloud,
  );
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
  const dailyTasks = tasks.filter((t) => (t.kind === "daily-checkin" || t.kind === "manual-checkin") && t.site === dailySite);
  const current = kind === "daily-checkin" ? dailyTasks.find((t) => t.id === target) : undefined;
  const selected = candidates.find((s) => s.id === manualSite) ?? candidates[0];
  const binding = !!newCheckin?.task;
  const creating = !binding && !current;
  const zepp = kind === "zepp-step";
  const presetId = zepp ? matchPreset(currentStep) : null;
  const template = templates.find((item) => item.id === newCheckin?.template);
  const reminder = kind === "manual-checkin";
  const automatic = kind === "daily-checkin";
  // 跨午夜的错峰时点会被跳过，次数按实际生成的各账号时间表统计。
  const plans = zepp
    ? picked.map((id, i) => ({
        id,
        user: maskUser(enabledZepp.find((account) => account.id === id)?.user ?? ""),
        times: staggerTimes(times, i, currentStep.stagger_mins),
      }))
    : [];
  const runs = plans.reduce((sum, plan) => sum + plan.times.length, 0);
  const loginSite = workbuddy || xingchi || minimax;
  const compactLogin = kind === "daily-checkin" && loginSite && creating;
  const siteId = zepp ? "zepp" : automatic ? dailySite : reminder ? manualSite : (template?.id ?? "");
  const canCloud = creating && (zepp || (automatic && !agent));
  const cloudSelected = canCloud && remote;
  const { next } = useSchedule(
    current?.schedule ?? schedule,
    current?.enabled ?? true,
    (cloudSelected || !!current?.cloud) && automatic,
    "Asia/Shanghai",
  );
  const existing = tasks.find((t) =>
    zepp ? t.kind === "zepp-step" && picked.includes(t.account_id) : reminder && t.kind === "manual-checkin" && t.site === manualSite,
  );
  const stepProblem = zepp ? stepErrors(currentStep)[0] : undefined;
  const [blockedReason, invalidField]: [string | null, EditorField?] =
    busy || wbBusy
      ? [null]
      : zepp && !enabledZepp.length
        ? ["请先添加并启用 Zepp Life 账号"]
        : zepp && !picked.length
          ? ["请至少选择一个执行账号", "account"]
          : stepProblem
            ? [stepProblem, "step"]
            : zepp && picked.length > 1 && currentStep.stagger_mins > 15
              ? ["错峰不能超过 15 分钟", "stagger"]
              : kind === "site-checkin" && !template?.methods.length
                ? ["当前没有可用的签到模板"]
                : current?.cloud
                  ? ["请先切回本机再更新授权"]
                  : automatic && current?.kind !== "daily-checkin" && !compactLogin && !alias.trim()
                    ? ["请填写账号昵称", "alias"]
                    : creating && !times.length
                      ? ["请填写有效的执行时间", "time"]
                      : zepp && cloudSelected && tasks.some((t) => t.cloud && t.kind === "zepp-step" && picked.includes(t.account_id))
                        ? ["该账号已有云端刷步任务，请更换账号", "account"]
                        : [null];
  function locateProblem() {
    if (!invalidField) return;
    setPreview(false);
    if (invalidField === "step" && !bodyRef.current?.querySelector(".create-targets.is-error, .create-targets [aria-invalid=true]")) {
      navigate("custom");
    }
    requestFocus(invalidField);
  }
  const blocked = busy || wbBusy || !!blockedReason;
  const [draftPhase, setDraftPhase] = useState<"new" | "thinking" | "ready">("new");
  function updateDraftPhase() {
    // 切换模板后先建立初始快照。非受控凭据只判断是否填齐，不传给预览。
    if (catalog || !creating) return setDraftPhase("new");
    const required = automatic && checkinForm.current?.querySelectorAll<HTMLInputElement>(".create-daily input[required]");
    const incomplete = blockedReason || issue || (required && Array.from(required).some(field => !field.value.trim()));
    const phase = incomplete ? "thinking" : isDirty() ? "ready" : "new";
    if (phase !== draftPhase) setDraftPhase(phase);
  }
  useLayoutEffect(updateDraftPhase);

  function changePlatform(next: DailySite) {
    if (next !== dailySite) {
      if (next.startsWith("agentrouter")) setRemote(false);
      setIssue("");
      setDailySite(next);
      setTarget("");
      setAlias("");
      setStrategy("token");
    }
    navigate(null);
  }

  function switchReminder() {
    if (manualSite !== "workbuddy" && manualSite !== "xingchi") return;
    // 在新建过程中切换时，避免覆盖用户已经填写的后台计划。
    if (!drafts["daily-checkin"]) setDrafts({ ...drafts, "daily-checkin": draft });
    choose("daily-checkin");
    changePlatform(manualSite);
  }

  function choose(next: TaskKind) {
    if (next === kind) return;
    setRemote(false);
    setIssue("");
    if (next === "site-checkin") {
      // 现有入口在模板还没加载时会发起重试。
      if (!templates.length) {
        void onAddTask(next);
        return;
      }
      const first = templates[0];
      const saved = siteDraft && templates.find((item) => item.id === siteDraft.template);
      onNewCheckin(
        saved?.methods.some((method) => method.id === siteDraft?.method)
          ? siteDraft
          : { template: first.id, method: first.methods[0]?.id ?? "" },
      );
    } else {
      if (newCheckin) setSiteDraft(newCheckin);
      onNewCheckin(null);
    }
    navigate(null);

    setAlias("");
    setStrategy("token");
    setKind(next);
    setTarget("");
  }

  function selectApp(app: Choice) {
    setRemote(false);
    setIssue("");
    setCatalog(false);
    navigate(null);
    choose(app.kind);
    if (app.kind === "daily-checkin") changePlatform(app.id as DailySite);
    if (app.kind === "manual-checkin") setManualSite(app.id);
    if (app.kind === "site-checkin") {
      const t = templates.find((t) => t.id === app.id);
      if (t && t.id !== newCheckin?.template) onNewCheckin({ template: t.id, method: t.methods[0]?.id ?? "" });
    }
  }
  const plan: TaskCreatePlan = {
    name: draft.name.trim() || undefined,
    schedule,
    ...(cloudSelected && { start_paused: true }),
    ...(zepp ? { account_ids: picked, zepp: currentStep } : {}),
  };
  async function authorized(id: string, message: string) {
    setBusy(true);
    try {
      if (cloudSelected) await onFinishCloud([id]);
      else {
        await onReload();
        taskSaved();
        onNotify(message);
      }
      onClose();
    } catch (err) {
      onNotify(String(err), "error");
    } finally {
      setBusy(false);
    }
  }
  async function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    if (page) {
      navigate(null);
      return;
    }
    setPreview(false);
    if (blocked) return locateProblem();
    if (cloudSelected) {
      if (!cloud.cloud?.paired) {
        setConnect(true);
        return;
      }
      if (trialBlocked(trial)) { setIssue("云端托管不可用，可选择本地执行或开通会员"); return; }
      setConfirmCloud(true);
      return;
    }
    await create(event.currentTarget);
  }
  async function confirm() {
    setConfirmCloud(false);
    setBusy(true);
    try {
      const quota = await api.checkCloudQuota();
      if (quota) {
        setIssue(quota.error || "云端名额不足");
        return;
      }
    } catch (err) {
      setIssue("无法核对云端名额：" + String(err));
      return;
    } finally {
      setBusy(false);
    }
    if (checkinForm.current) await create(checkinForm.current);
  }
  async function create(form: HTMLFormElement) {
    setIssue("");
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
          const id = await api.bindDailyLogin(
            { site: dailySite, alias, target: current?.id, login, password, strategy },
            current ? undefined : plan,
          );
          await authorized(id, strategy === "password" ? "账号已保存，执行前会自动登录" : "账号已保存，密码不会留在本机");
          return;
        }
        const token = String(fields.get("access") ?? "").trim();
        (form.elements.namedItem("access") as HTMLInputElement).value = "";
        const passwordField = form.elements.namedItem("password") as HTMLInputElement | null;
        if (passwordField) passwordField.value = "";
        if (!token) return onNotify("请填写访问令牌", "error");
        const auth = {
          site: dailySite,
          alias: String(fields.get("alias") ?? "").trim(),
          target: current?.id,
          token,
          ...(claim && { password: String(fields.get("password") ?? "") }),
          ...(agent && { accountId: String(fields.get("accountId") ?? "").trim() }),
        };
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

  const title = zepp ? "Zepp Life" : automatic ? platformName : reminder ? selected.label : (template?.label ?? "站点签到");
  function goBack() {
    if (preview) {
      togglePreview();
      return;
    }
    if (page) {
      navigate(null);
      return;
    }
    if (isDirty()) {
      setBack(true);
      setConfirmLeave(true);
      return;
    }
    selectedOnce.current = false;
    setCatalog(true);
  }
  const action = {
    "zepp-step": picked.length > 1 ? `创建 ${picked.length} 条任务` : "创建任务",
    "manual-checkin": "创建提醒",
    "site-checkin": binding ? "绑定账号" : "绑定账号并创建",
    "daily-checkin": wbBusy
      ? "正在登录…"
      : current?.kind === "manual-checkin" && loginSite
        ? "授权并升级提醒"
        : workbuddy
          ? current
            ? "重新登录并更新"
            : "登录 WorkBuddy"
          : xingchi
            ? current
              ? "重新登录并更新"
              : "登录星驰"
            : minimax
              ? current
                ? "重新登录并更新"
                : "登录 MiniMax Code"
              : current?.kind === "manual-checkin"
                ? "验证并升级提醒"
                : current
                  ? "验证并更新授权"
                  : "验证并创建任务",
  }[kind];

  // 计划页入场动画的 transform 会让 fixed 遮罩跟着列表滚动并被裁掉。
  return createPortal(
    <>
      <div
        className="modal-overlay create-overlay ed-layer"
        onClick={requestClose}
        onMouseDown={(event) => {
          // 不让遮罩在打开离开确认前抢走当前输入框的焦点。
          if (event.target === event.currentTarget) event.preventDefault();
        }}
      >
        <div
          className={"ed-box create-card " + (catalog ? "ed-choose" : binding ? "is-binding" : "ed-full")}
          ref={cardRef}
          role="dialog"
          aria-modal="true"
          aria-labelledby="task-create-title"
          tabIndex={-1}
          onClickCapture={(event) => {
            if (!catalog || !(event.target instanceof Element)) return;
            const tile = event.target.closest<HTMLButtonElement>(".ed-tile");
            if (tile) catalogTrigger.current = { value: tile.value, kind: tile.dataset.kind, recent: !!tile.closest(".recent") };
          }}
          onClick={(event) => event.stopPropagation()}
        >
          {catalog ? (
            <Catalog
              tasks={tasks}
              logs={logs}
              templates={templates}
              select={selectApp}
              close={requestClose}
              custom={() => {
                choose("site-checkin");
                setKind("site-checkin");
                setCatalog(false);
                navigate("add");
              }}
            />
          ) : (
            <>
              <header>
                {!binding && !preset && (
                  <button className="ed-icon" disabled={busy || wbBusy} onClick={goBack} aria-label="返回">
                    <ArrowLeft />
                  </button>
                )}
                <Logo app={{ id: siteId }} />
                <div className="ed-identity">
                  <h2 id="task-create-title">{title}</h2>
                  <small>
                    {binding ? "绑定站点账号" : current ? "更新授权" : copy ? "复制任务" : "新建任务"} ·{" "}
                    {zepp ? "每日步数" : automatic ? method : reminder ? "手动提醒" : "浏览器绑定"}
                  </small>
                </div>
                {automatic && (
                  <button className="ed-link create-selection" disabled={wbBusy || busy} onClick={() => navigate("daily")}>
                    更换平台
                    <ChevronDown size={14} />
                  </button>
                )}
                <span className="push" />
                {canCloud ? (
                  <div className="ed-location">
                    {[false, true].map((c) => (
                      <button
                        key={String(c)}
                        disabled={busy || wbBusy}
                        aria-pressed={remote === c}
                        onClick={() => {
                          setRemote(c);
                          setIssue("");
                        }}
                      >
                        {c ? <Cloud /> : <Monitor />}
                        {c ? "云端" : "本地"}
                      </button>
                    ))}
                  </div>
                ) : (
                  <small>
                    <Monitor size={15} />
                    {current?.cloud ? "云端执行" : "仅本地执行"}
                  </small>
                )}
                <button type="button" className="ed-icon" onClick={requestClose} disabled={busy} aria-label="关闭">
                  <X />
                </button>
              </header>
              <form
                ref={checkinForm}
                className={binding ? "create-form checkin-form" : "create-form"}
                onSubmit={submit}
                onInvalidCapture={(event) => {
                  const field = event.target as HTMLInputElement;
                  // 多个必填项同时无效时只定位第一项，窄窗先切回编辑页。
                  if (preview) event.preventDefault();
                  if (field !== event.currentTarget.querySelector("input:invalid, select:invalid, textarea:invalid")) return;
                  if (!preview) return focusEditorField(field);
                  setPreview(false);
                  requestAnimationFrame(() => field.form?.reportValidity());
                }}
              >
                {!binding && (
                  <button type="button" className="ed-strip" ref={previewTrigger} aria-expanded={preview} onClick={togglePreview}>
                    <CalendarDays size={15} />
                    {next ? next.day + " " + next.time : current && !current.enabled ? "已暂停" : "请设置时间"}
                    <span className="push" />
                    {preview ? "返回编辑" : "执行预览"}
                    <ChevronRight size={14} />
                  </button>
                )}
                <div className={preview ? "ed-layout see" : "ed-layout"}>
                  <div className="ed-body" ref={bodyRef}>
                    {page && (
                      <>
                        <div className="create-subhead">
                          <button type="button" disabled={busy} className="create-link create-back" onClick={() => navigate(null)}>
                            <ArrowLeft size={16} />
                            返回
                          </button>
                          <h3>{titles[page]}</h3>
                        </div>
                        {page === "account" && (
                          <AddAccount
                            busy={busy}
                            setBusy={setBusy}
                            onAdded={async (id) => {
                              await onReload();
                              setPicked(batchCreate ? [...picked, id] : [id]);
                              navigate(null);
                            }}
                          />
                        )}
                        {page === "guide" && (
                          <>
                            <ZeppSteps checks={zeppChecks} onCheck={setZeppChecks} compact />
                            <p className="hint">步数写入成功但微信没收到？多半是第 2 步没做。</p>
                          </>
                        )}
                        {page === "custom" && (
                          <ZeppFields
                            spec={{ ...currentStep, kind: "zepp-step", account_id: "" }}
                            schedule={schedule}
                            onChange={(patch) => updateStep(patch as Partial<StepSettings>)}
                            onCommit={() => {}}
                          />
                        )}
                        {page === "more" && (
                          <div className="create-rules">
                            {compactLogin && (
                              <label className="field">
                                <span>账号昵称</span>
                                <input
                                  name="alias"
                                  placeholder="默认跟随账号，可留空"
                                  maxLength={24}
                                  value={alias}
                                  onChange={(event) => setAlias(event.target.value)}
                                />
                              </label>
                            )}
                            <label className="field create-name">
                              <span>任务名称</span>
                              <input
                                maxLength={100}
                                value={draft.name}
                                placeholder="留空自动命名"
                                onChange={(event) => edit({ name: event.target.value })}
                              />
                            </label>
                            <div className="field">
                              <span>随机延迟</span>
                              <RandomDelay value={draft.jitter} onChange={(jitter) => edit({ jitter })} />
                            </div>
                          </div>
                        )}
                        {page === "daily" && (
                          <CreateSitePicker
                            current={dailySite}
                            options={Object.entries(dailyPlatforms).map(([id, [label, note]]) => ({ id, label, note }))}
                            onSelect={(id) => changePlatform(id as DailySite)}
                          />
                        )}
                        {page === "manual" && (
                          <CreateSitePicker
                            current={manualSite}
                            options={candidates.map(({ id, label, origin }) => ({ id, label, note: hostOf(origin) }))}
                            onSelect={(id) => {
                              setManualSite(id);
                              navigate(null);
                            }}
                          />
                        )}
                        {page === "site" && (
                          <CreateSitePicker
                            current={template?.id ?? ""}
                            options={templates.map(({ id, label, origin }) => ({ id, label, note: hostOf(origin) }))}
                            onSelect={(id) => {
                              const next = templates.find((item) => item.id === id);
                              if (next && id !== template?.id) onNewCheckin({ template: id, method: next.methods[0]?.id ?? "" });
                              navigate(null);
                            }}
                          />
                        )}
                        {page === "add" && (
                          <AddCheckinSite
                            onTemplates={onTemplates}
                            notify={onNotify}
                            onChange={(value) => {
                              onNewCheckin(value);
                              navigate(null);
                            }}
                          />
                        )}
                      </>
                    )}
                    {/* 保持授权输入挂载，返回时无需重填。禁用隐藏字段，避免原生表单校验拦截子页。 */}
                    <fieldset disabled={busy || !!page} hidden={!!page}>
                      {creating && (automatic || reminder) && (siteId === "workbuddy" || siteId === "xingchi") && (
                        <div className="ed-modes" inert={wbBusy}>
                          <button type="button" aria-pressed={automatic} onClick={switchReminder} disabled={automatic}>
                            自动签到
                          </button>
                          <button
                            type="button"
                            aria-pressed={reminder}
                            disabled={reminder}
                            onClick={() => {
                              if (!drafts["manual-checkin"]) setDrafts({ ...drafts, "manual-checkin": draft });
                              setManualSite(siteId);
                              choose("manual-checkin");
                            }}
                          >
                            手动提醒
                          </button>
                        </div>
                      )}
                      {automatic && agent && creating && (
                        <div className="ed-modes" inert={wbBusy}>
                          {(["agentrouter-claim", "agentrouter"] as const).map((id) => (
                            <button type="button" key={id} aria-pressed={dailySite === id} onClick={() => changePlatform(id)}>
                              {dailyPlatforms[id][1]}
                            </button>
                          ))}
                        </div>
                      )}
                      {kind === "zepp-step" &&
                        (enabledZepp.length === 0 ? (
                          <p className="hint">
                            还没有启用的 Zepp Life 账号。
                            <button type="button" className="create-link" onClick={() => navigate("account")}>
                              添加账号
                            </button>
                          </p>
                        ) : (
                          <section className="create-accounts">
                            <div className="create-line">
                              <h3>
                                <UserRound size={16} />
                                执行账号{enabledZepp.length > 1 && <small>{batchCreate ? "可多选" : "单选"}</small>}
                              </h3>
                              <button type="button" className="create-link" onClick={() => navigate("account")}>
                                添加账号
                              </button>
                              <button type="button" className="create-link zepp-guide-toggle" onClick={() => navigate("guide")}>
                                <CircleHelp size={14} aria-hidden="true" />
                                {firstSetup ? "首次刷步前准备" : "刷步前准备"}
                              </button>
                            </div>
                            <div className="account-picks" role="group" aria-label="执行账号">
                              {enabledZepp.map((account) => (
                                <label key={account.id} className="account-pick">
                                  <input
                                    type={batchCreate ? "checkbox" : "radio"}
                                    name="zepp-account"
                                    checked={picked.includes(account.id)}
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
                                  <button type="button" className="secondary-link" onClick={onUpgrade}>
                                    升级会员
                                  </button>
                                )}
                              </p>
                            )}
                            {picked.length > 1 && (
                              <label className="create-stagger">
                                账号间错峰
                                <NumberField
                                  label="多账号错峰分钟数"
                                  unit="分钟"
                                  min={0}
                                  max={15}
                                  value={currentStep.stagger_mins}
                                  onChange={(stagger_mins) => updateStep({ stagger_mins })}
                                />
                              </label>
                            )}
                          </section>
                        ))}
                      {automatic && (
                        <div className="checkin-form create-daily" key={dailySite} onInput={updateDraftPhase}>
                          {dailyTasks.length > 0 && (
                            <label className="field">
                              <span>账号任务</span>
                              <select
                                disabled={wbBusy}
                                value={current?.id ?? ""}
                                onChange={(e) => {
                                  setTarget(e.target.value);
                                  setAlias("");
                                  setStrategy("token");
                                }}
                              >
                                <option value="">添加新账号</option>
                                {dailyTasks.map((t) => (
                                  <option key={t.id} value={t.id}>
                                    {t.name} · {t.kind === "manual-checkin" ? "升级提醒" : "更新授权"}
                                  </option>
                                ))}
                              </select>
                            </label>
                          )}
                          {current?.cloud ? (
                            <p className="hint">
                              {agent
                                ? "请先将此账号切回本机再更新授权。切回后当前版本无法再次开启云端执行。"
                                : "请先将此账号切回本机，更新授权后再切回云端。"}
                            </p>
                          ) : (
                            <>
                              {current?.kind !== "daily-checkin" && !compactLogin && (
                                <label className="field">
                                  <span>账号昵称</span>
                                  <input
                                    key={dailySite + target}
                                    name="alias"
                                    placeholder="例如 主号"
                                    required
                                    maxLength={24}
                                    value={alias}
                                    onChange={(event) => setAlias(event.target.value)}
                                  />
                                </label>
                              )}
                              {/* WorkBuddy 用官方登录流程：用户不需要知道「访问令牌」是什么，*/
                              /* 计费接口还必须有 uid 与 domain，手填一个令牌根本拿不到 */}
                              {workbuddy ? (
                                <WorkbuddyLogin
                                  key={String(cloudSelected)}
                                  ref={wbRef}
                                  showTrigger={false}
                                  site={workbuddySite}
                                  alias={alias}
                                  target={target || undefined}
                                  plan={creating ? plan : undefined}
                                  notify={onNotify}
                                  onBusy={setWbBusy}
                                  onDone={(id) => void authorized(id, "WorkBuddy 账号已保存，后续会自动续期")}
                                />
                              ) : passwordSite ? (
                                <>
                                  {/* 账号密码直连：这几家的登录接口没有开人机验证，
                        后端登录一次就能换到长期凭据，用户不必去找「访问令牌」 */}
                                  <div className="create-credentials">
                                    <label className="field">
                                      <span>站点账号</span>
                                      <input
                                        key={dailySite + target}
                                        name="login"
                                        required
                                        autoComplete="username"
                                        maxLength={128}
                                        placeholder="邮箱或用户名"
                                      />
                                    </label>
                                    <label className="field">
                                      <span>站点密码</span>
                                      <input
                                        key={"pw" + target}
                                        name="password"
                                        type="password"
                                        required
                                        autoComplete="current-password"
                                        maxLength={512}
                                      />
                                    </label>
                                  </div>
                                  <div className="field">
                                    <span>授权方式</span>
                                    <div className="choice-cards" role="radiogroup" aria-label="授权方式">
                                      <label className="choice-card">
                                        <input
                                          type="radio"
                                          name="strategy"
                                          value="token"
                                          checked={strategy === "token"}
                                          onChange={() => setStrategy("token")}
                                        />
                                        <span>
                                          <strong>换长期令牌</strong>
                                          <small>推荐 · 密码不留存</small>
                                        </span>
                                      </label>
                                      <label className="choice-card">
                                        <input
                                          type="radio"
                                          name="strategy"
                                          value="password"
                                          checked={strategy === "password"}
                                          onChange={() => setStrategy("password")}
                                        />
                                        <span>
                                          <strong>保存密码</strong>
                                          <small>每次执行前登录</small>
                                        </span>
                                      </label>
                                    </div>
                                  </div>
                                  <p className="hint">
                                    {strategy === "token"
                                      ? "仅登录时使用密码，换取可吊销的长期令牌。"
                                      : "账号密码加密保存，每次执行前登录。"}
                                  </p>
                                </>
                              ) : xingchi ? (
                                <XingchiLogin
                                  key={String(cloudSelected)}
                                  ref={xcRef}
                                  showTrigger={false}
                                  alias={alias}
                                  target={target || undefined}
                                  plan={creating ? plan : undefined}
                                  notify={onNotify}
                                  onBusy={setWbBusy}
                                  onDone={(id) => void authorized(id, "星驰账号已保存，后续会自动续期")}
                                />
                              ) : minimax ? (
                                <MinimaxLogin
                                  key={String(cloudSelected)}
                                  ref={mmRef}
                                  showTrigger={false}
                                  alias={alias}
                                  target={target || undefined}
                                  plan={creating ? plan : undefined}
                                  notify={onNotify}
                                  onBusy={setWbBusy}
                                  onDone={(id) => void authorized(id, "MiniMax Code 账号已保存，后续会自动续期")}
                                />
                              ) : (
                                <>
                                  <label className="field">
                                    <span>{agent ? "个人访问令牌" : dailySite === "modelscope" ? "魔搭访问令牌" : "星驰面板访问令牌"}</span>
                                    <input
                                      key={dailySite + target}
                                      name="access"
                                      type="password"
                                      required
                                      autoComplete="off"
                                      maxLength={4096}
                                    />
                                  </label>
                                  {claim ? (
                                    <>
                                      <label className="field">
                                        <span>AgentRouter 站内密码</span>
                                        <input key={target} name="password" type="password" required autoComplete="off" maxLength={512} />
                                      </label>
                                      <p className="hint">先核对流水，未到账时自动登录领取。凭据保存在本机。</p>
                                    </>
                                  ) : (
                                    <p className="hint">
                                      {dailySite === "agentrouter" ? (
                                        "仅查询本人账号的余额与今日签到流水，不登录、不领取。需要站点允许查询个人流水的访问令牌，不能使用模型密钥。"
                                      ) : dailySite === "modelscope" ? (
                                        <>
                                          粘贴从魔搭控制台生成的 ms- 访问令牌（也可贴整段 Cookie）。
                                          <button
                                            type="button"
                                            className="secondary-link"
                                            onClick={() =>
                                              void openUrl("https://www.modelscope.cn/my/myaccesstoken").catch(() =>
                                                onNotify("无法打开浏览器，请手动访问 https://www.modelscope.cn/my/myaccesstoken", "error"),
                                              )
                                            }
                                          >
                                            去魔搭创建访问令牌
                                          </button>
                                        </>
                                      ) : (
                                        "仅使用本人获准用于签到的令牌。"
                                      )}
                                      先只读验证，加密保存在本机。{agent ? "新任务仅在本机执行。" : "切换云端时才会上传，"}过期需重新授权。
                                    </p>
                                  )}
                                </>
                              )}
                            </>
                          )}
                        </div>
                      )}
                      {reminder && (
                        <div className="checkin-form create-manual">
                          <h3>提醒目标</h3>
                          <SiteButton
                            site={{ id: manualSite, label: selected.label, note: selected.origin }}
                            onOpen={() => navigate("manual")}
                          />
                          <div className="create-notice">
                            <Bell size={18} />
                            <div>
                              <b>到点通知你，自行完成签到</b>
                              <p className="hint">无需授权账号或填写密码。</p>
                            </div>
                          </div>
                          {manualSite === "workbuddy" || manualSite === "xingchi" ? (
                            <button type="button" className="create-link" onClick={switchReminder}>
                              切换到 {selected.label} 后台签到
                              <ArrowRight size={15} />
                            </button>
                          ) : (
                            <p className="hint">{selected.note}</p>
                          )}
                        </div>
                      )}
                      {newCheckin && (
                        <CheckinForm
                          templates={templates}
                          value={newCheckin}
                          onChange={onNewCheckin}
                          onOpen={navigate}
                          onTemplates={onTemplates}
                          hint={statusHint}
                          notify={onNotify}
                        />
                      )}
                      {zepp && enabledZepp.length > 0 && (
                        <section className="create-zepp">
                          <div className="create-line">
                            <h3>
                              <Footprints size={16} />
                              步数目标
                            </h3>
                            <label className="create-preset">
                              套用预设
                              <ChevronDown size={14} />
                              <select
                                aria-label="步数预设"
                                value={presetId ?? "custom"}
                                onChange={(event) => {
                                  const choice = STEP_PRESETS.find((item) => item.id === event.target.value);
                                  setStep(choice ? { ...currentStep, ...choice.patch } : defaultStepSettings());
                                }}
                              >
                                <option value="custom" disabled>
                                  选择步数方案
                                </option>
                                {STEP_PRESETS.map((item) => (
                                  <option key={item.id} value={item.id}>
                                    {item.label} · {item.desc}
                                  </option>
                                ))}
                                <option value="default">恢复默认步数设置</option>
                              </select>
                            </label>
                            <button type="button" className="create-link" onClick={() => navigate("custom")}>
                              <Settings2 size={14} />
                              自定义
                            </button>
                          </div>
                          <StepTarget currentStep={currentStep} updateStep={updateStep} custom={() => navigate("custom")} />
                          <p className="hint">
                            {currentStep.step_mode === "range" && currentStep.ramp_floor_pct < 100
                              ? "按时刻折算，" + currentStep.ramp_end + " 起使用完整区间。"
                              : currentStep.step_mode === "incremental"
                                ? "按当天已有步数计算追加量。"
                                : "每次显示当天目标总步数。"}
                            {currentStep.keep_higher &&
                              currentStep.verify &&
                              currentStep.step_mode !== "incremental" &&
                              " 已开启只增不减。"}
                          </p>
                          {stepWarnings(currentStep).map((warning) => (
                            <p key={warning} className="hint">
                              {warning}
                            </p>
                          ))}
                        </section>
                      )}
                      {creating && (
                        <div className="ed-schedule" inert={wbBusy}>
                          <Times
                            key={kind}
                            value={draft.text}
                            onInput={(text) => edit({ text })}
                            onChange={(values) => edit({ text: values.join(" ") })}
                          />
                          <div className="ed-repeat">
                            <h4>
                              <CalendarDays />
                              重复
                            </h4>
                            <WeekdayPicker value={draft.weekdays} onChange={(weekdays) => edit({ weekdays })} />
                          </div>
                        </div>
                      )}
                    </fieldset>
                  </div>
                  {!binding && (
                    <Preview
                      phase={busy || wbBusy ? "executing" : confirmCloud || confirmLeave || connect ? "waitConfirm"
                        : page ? "thinking" : !creating ? "waitConfirm" : draftPhase}
                      siteId={siteId}
                      kind={kind}
                      schedule={current?.schedule ?? schedule}
                      enabled={current?.enabled ?? true}
                      cloud={cloudSelected || !!current?.cloud}
                      timezone={automatic ? "Asia/Shanghai" : undefined}
                      step={zepp ? currentStep : undefined}
                      plans={plans}
                      error={stepProblem}
                    >
                      {canCloud && <p>{cloudSelected ? "关机也能执行 · " + (trialLabel(trial) || "确认后交给云端") : "本地免费执行，需保持电脑开机"}
                        {cloudSelected && trialBlocked(trial) && onUpgrade && <button type="button" className="secondary-link" onClick={onUpgrade}>查看套餐</button>}
                      </p>}
                      {zepp && plans.length > 1 && !stepProblem && <p>步数目标 · {stepTarget(currentStep)}</p>}
                      {existing && <p>已有「{existing.name}」，将另建一条计划。</p>}
                      {current && <p>更新授权会保留原任务的时间和启用状态。</p>}
                      {template && statusHint(template) && <p>{statusHint(template)}</p>}
                    </Preview>
                  )}
                </div>
                <footer>
                  {creating && !page && (
                    <button
                      type="button"
                      className="create-link create-advanced"
                      disabled={busy || wbBusy}
                      onClick={() => navigate("more")}
                    >
                      <Settings2 size={15} />
                      更多设置
                    </button>
                  )}
                  {issue && !page ? (
                    <small className="ed-warn" role="alert" ref={issueRef} tabIndex={-1}>
                      {issue}
                    </small>
                  ) : page ? (
                    <span className="hint">{page === "add" ? "识别后确认添加站点" : "返回后保留当前设置"}</span>
                  ) : blockedReason ? (
                    <span className="hint create-block-reason" role="status">
                      <CircleAlert size={16} aria-hidden="true" />
                      {invalidField ? (
                        <button type="button" title="定位到需要修改的字段" onClick={locateProblem}>{blockedReason}</button>
                      ) : blockedReason}
                    </span>
                  ) : !creating ? (
                    <span className="hint">保留原任务的时间和启用状态</span>
                  ) : zepp ? (
                    <span className="hint create-quota" role="status">
                      共 {picked.length} 条任务，{draft.weekdays.length === 7 ? "每天" : "每个执行日"}共 {runs} 次
                    </span>
                  ) : (
                    <span className="hint">
                      {compactLogin
                        ? "授权成功后自动创建任务"
                        : reminder
                          ? "仅提醒，不会自动领取"
                          : newCheckin
                            ? "浏览器绑定成功后创建"
                            : "验证成功后创建任务"}
                    </span>
                  )}
                  <button type="button" className="btn btn-ghost create-cancel push" onClick={requestClose} disabled={busy}>
                    取消
                  </button>
                  {page ? (
                    <button key="back" disabled={busy} type="button" className="btn btn-primary" onClick={() => navigate(null)}>
                      返回任务
                    </button>
                  ) : (
                    <button key="submit" type="submit" className="btn btn-primary" aria-busy={busy || wbBusy} disabled={blocked} title={blockedReason ?? undefined}>
                      {(busy || wbBusy) && <span className="spinner" aria-hidden="true" />}
                      {busy ? (kind === "daily-checkin" ? "正在验证…" : kind === "site-checkin" ? "正在开始绑定…" : "正在创建…") : action}
                    </button>
                  )}
                </footer>
              </form>
            </>
          )}
        </div>
      </div>
      {connect && (
        <BaseDialog aria-label="登录云端" initialFocus='input[type="email"]' blocked={cloud.busy} onDismiss={() => setConnect(false)}>
          <CloudAccess
            cloud={cloud}
            purpose="创建云端任务"
            onCancel={() => setConnect(false)}
            onConnected={() => {
              setConnect(false);
              setConfirmCloud(true);
            }}
            onNotice={onNotify}
          />
        </BaseDialog>
      )}
      {confirmCloud && (
        <BaseDialog className="task-unsaved-dialog" aria-label="确认创建云端任务" initialFocus=".btn-ghost" onDismiss={() => setConfirmCloud(false)}>
          <h2>确认创建云端任务</h2>
          {trial && trial.state !== "paid" && <p>{trialLabel(trial)}{trial.state === "eligible" && "，到期暂停，不自动扣款。"}</p>}
          <p>
            将加密上传
            {zepp
              ? picked.length + " 个 Zepp Life 账号和密码"
              : title + (passwordSite && strategy === "password" ? " 账号和密码" : " 授权凭据")}
            及计划。由云端执行，本机不再执行。
          </p>
          <div className="modal-actions">
            <button className="btn btn-ghost" onClick={() => setConfirmCloud(false)}>
              取消
            </button>
            <button className="btn btn-primary" disabled={trialBlocked(trial)} onClick={() => void confirm()}>
              确认并继续
            </button>
          </div>
        </BaseDialog>
      )}
      {confirmLeave && (
        <BaseDialog className="task-unsaved-dialog" aria-label="尚有未保存的新任务" initialFocus=".btn-primary" onDismiss={() => setConfirmLeave(false)}>
          <h2>尚有未保存的新任务</h2>
          <p>关闭后，已填写的内容将被清除。</p>
          <div className="modal-actions">
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => {
                if (!back) {
                  onClose();
                  return;
                }
                setConfirmLeave(false);
                setDrafts({});
                setTarget("");
                setAlias("");
                setStrategy("token");
                setStep(defaultStepSettings());
                setPicked(enabledZepp.length === 1 ? [enabledZepp[0].id] : []);
                setSiteDraft(null);
                onNewCheckin(null);
                setKind("zepp-step");
                setRemote(false);
                setCatalog(true);
                selectedOnce.current = false;
              }}
            >
              放弃创建
            </button>
            <button type="button" className="btn btn-primary" onClick={() => setConfirmLeave(false)}>
              继续编辑
            </button>
          </div>
        </BaseDialog>
      )}
    </>,
    document.querySelector(".app") ?? document.body,
  );
}
