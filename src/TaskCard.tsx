import { openUrl } from "@tauri-apps/plugin-opener";
import candidates from "../src-tauri/assets/sites/签到候选.json";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Bell,
  CalendarDays,
  Copy,
  X,
  Settings2,
  ChevronRight,
  ChevronDown,
  CircleAlert,
  CircleCheck,
  Cloud,
  Ellipsis,
  Footprints,
  Gift,
  History,
  KeyRound,
  Monitor,
  Play,
  Trash2,
} from "lucide-react";
import StepTarget from "./TaskEditor/StepTarget";
import Times from "./TaskEditor/Times";
import Preview, { useSchedule } from "./TaskEditor/Preview";
import { Logo, siteOf } from "./TaskEditor/Catalog";
import RandomDelay from "./RandomDelay";
import "./TaskEditor/editor.css";
import CloudField from "./TaskCard/CloudField";
import ZeppFields from "./TaskCard/ZeppFields";
import IntervalFill from "./TaskCard/IntervalFill";
import LocationDialog, { type LocationAction } from "./TaskCard/LocationDialog";
import QuotaDialog from "./TaskCard/QuotaDialog";
import type { CloudCtl } from "./App/useCloud";
import {
  api,
  KIND_LABEL,
  maskUser,
  type Account,
  type CloudQuotaError,
  type Schedule,
  type RunRecord,
  type SiteCheckinTask,
  type SiteConnection,
  type SiteTemplate,
  type TaskConfig,
  type TaskPatch,
  type TaskStatus,
} from "./api";
import {
  checkinDetail,
  checkinTone,
  cloudBlockReason,
  checkinAuth,
  runBlockReason,
  siteVerification,
  taskCanRun,
  zeppAccountLabel,
  zeppResultAccount,
} from "./checkin";

import BaseDialog from "./BaseDialog";
import Receipt, { type ReceiptControl } from "./TaskCard/任务回执";
import { displayTime, nextCloudTime, taskResult, type CloudSnapshot } from "./planState";
import { parseTimes } from "./timeEditor";
import WeekdayPicker, { weekdayText as formatWeekdays } from "./WeekdayPicker";
import { stepSettingsOf, stepModeLabel } from "./zeppPlan";
import { stepErrors } from "./zeppPresets";
import { StepCompact } from "./TaskCard/StepPreview";
import { balanceText, stepText, uncertainStep, zeppDeviceStatus } from "./执行明细";
import { useTwoStep } from "./useTwoStep";
import SiteLogo from "./brand/SiteLogo";
import { siteBrand } from "./brand/sites";
import { useLocalDay } from "./useNow";
import type { Notify } from "./App/useToast";

/** 从最近一次回执里取「今日已写入步数」，供预览用；不是今天的回执不算。 */
function latestCurrent(record?: RunRecord): number | null {
  if (!record || !record.time) return null;
  const now = new Date();
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  if (!record.time.startsWith(today)) return null;
  const row = record.results.find((r) => r.success && typeof r.cloud_step === "number") ?? record.results.find((r) => r.success && typeof r.step === "number");
  const v = row?.cloud_step ?? row?.step;
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

interface Props {
  onCopy?: (item: TaskConfig) => void;
  onEditAuth?: (item: TaskConfig) => void;
  receipt?: ReceiptControl;
  onDrawerChange?: (open: boolean) => void;
  task: TaskConfig;
  snapshot?: CloudSnapshot;
  /** 全部 Zepp Life 账号：刷步任务按绑定的账号 ID 展示与校验 */
  accounts: Account[];
  /** 全部任务：云端刷步同一账号只能有一条，判定时要看别的任务 */
  tasks?: TaskConfig[];
  record?: RunRecord;
  resultState?: ReturnType<typeof taskResult>;
  onViewLog?: (id: string) => void;
  status?: TaskStatus;
  running: boolean;
  /** 正在执行的任务 id：只有这一张卡显示转圈，其余禁用并说明原因 */
  runningTaskId?: string | null;
  /** 站点授权与模板：签到任务据此显示绑定状态 */
  connections?: SiteConnection[];
  templates?: SiteTemplate[];
  /** 兼容旧调用方，任务卡编辑已在抽屉草稿中完成。 */
  onChange?: (patch: TaskPatch) => void;
  /** 有账号绑定正在进行。同一时刻只允许一个，其余的绑定按钮先停下 */
  binding?: boolean;
  onCommit: (taskDraft?: TaskConfig) => Promise<boolean>;
  onChangeSchedule: (patch: Partial<Schedule>) => void;
  /** `force` 只在最小间隔二次确认点「仍要执行」时为 true */
  onRun: (force?: boolean) => void | Promise<void>;
  onConfirmManual?: (id: string, day: string) => Promise<void>;
  onRemove: () => void;
  /** 签到任务：绑定账号，或给已有授权重新登录 */
  onBind?: (task: SiteCheckinTask, mode: "bind" | "reauth") => void;
  onUnbind?: (task: SiteCheckinTask) => void;
  /**
   * 开关「由云端执行」。开启时后端要先上传凭据（站点签到会开一次无头浏览器读登录会话），
   * 要等几秒；没成时带着后端给的原因 reject，原因留在这张卡片上。
   */
  onSetCloud?: (task: TaskConfig, enabled: boolean) => Promise<void>;
  cloud?: CloudCtl;
  /** 超额引导里「管理名额」跳云端中心 */
  onViewCloud?: (task: TaskConfig) => void;
  /** 超额引导里「升级会员」就地弹出会员升级弹框 */
  onUpgrade?: (task: TaskConfig) => void;
  handingOff?: boolean;
  /** 删除已进入待确认态：按钮要显式变成「确认删除」，否则用户会重复误点 */
  removeArmed?: boolean;
  onNotify: Notify;
}

export default function TaskCard({
  receipt,
  onCopy,
  onEditAuth,
  onDrawerChange,
  task,
  record,
  resultState,
  snapshot,
  accounts,
  tasks = [],
  onViewLog,
  status,
  running,
  runningTaskId = null,
  connections = [],
  templates = [],
  binding = false,
  onCommit,
  onRun,
  onConfirmManual,
  onRemove,
  onBind,
  onUnbind,
  onSetCloud,
  cloud,
  onViewCloud,
  onUpgrade,
  handingOff = false,
  removeArmed = false,
  onNotify,
}: Props) {
  const [open, showDrawer] = useState(false);
  const [draft, setDraft] = useState<TaskConfig>(() => structuredClone(task));
  const [saving, setSaving] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [confirmLeave, setConfirmLeave] = useState(false);
  const [timeDraft, setTimeDraft] = useState<string | null>(null);
  const baseline = useRef(JSON.stringify(task));
  const baselineTask = useRef(structuredClone(task));
  const editedFields = useRef(new Set<string>());
  const draftSignature = useMemo(() => JSON.stringify(draft), [draft]);
  const taskSignature = useMemo(() => JSON.stringify(task), [task]);
  const dirty = draftSignature !== baseline.current || timeDraft !== null;
  useEffect(() => {
    const warnBeforeClose = (event: BeforeUnloadEvent) => {
      if (!open || !dirty) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warnBeforeClose);
    return () => window.removeEventListener("beforeunload", warnBeforeClose);
  }, [dirty, open]);
  useEffect(() => {
    if (!open || taskSignature === JSON.stringify(baselineTask.current)) return;
    const previous = baselineTask.current;
    const nextDraft = structuredClone(draft);
    const nextBaseline = structuredClone(task);
    for (const key of Object.keys(task) as Array<keyof TaskConfig>) {
      if (key === "schedule") continue;
      if (!editedFields.current.has(key) && JSON.stringify(draft[key]) === JSON.stringify(previous[key])) {
        (nextDraft as unknown as Record<string, unknown>)[key] = task[key];
      }
    }
    for (const key of Object.keys(task.schedule) as Array<keyof Schedule>) {
      if (!editedFields.current.has(`schedule.${key}`) && JSON.stringify(draft.schedule[key]) === JSON.stringify(previous.schedule[key])) {
        (nextDraft.schedule as unknown as Record<string, unknown>)[key] = task.schedule[key];
      }
    }
    baselineTask.current = nextBaseline;
    baseline.current = JSON.stringify(nextBaseline);
    setDraft(nextDraft);
  }, [draft, open, task]);
  const [quick, setQuick] = useState(false);
  const [anchor, setAnchor] = useState({ left: 0, top: 0 });
  const stepDetails = useRef<HTMLDetailsElement>(null);
  function customize() {
    if (!stepDetails.current) return;
    stepDetails.current.open = true;
    stepDetails.current.scrollIntoView?.({ block: "start" });
  }
  const [menu, setMenu] = useState(false);
  const [see, setSee] = useState(false);
  function showSchedule(event: React.MouseEvent<HTMLButtonElement>) {
    const { left, top } = event.currentTarget.getBoundingClientRect();
    setAnchor({ left: left - 122, top: top - 124 });
    setOpen(true);
    setQuick(true);
  }
  function setOpen(value: boolean) {
    setQuick(false);
    setSee(false);
    setMenu(false);
    if (value) {
      const fresh = structuredClone(task);
      setDraft(fresh);
      baseline.current = JSON.stringify(fresh);
      baselineTask.current = structuredClone(fresh);
      editedFields.current.clear();
      setTimeDraft(null);
      setSaveError(null);
      setSaved(false);
      setConfirmLeave(false);
    }
    showDrawer(value);
    onDrawerChange?.(value);
  }
  function dismissDrawer() {
    if (saving) return;
    if (dirty) setConfirmLeave(true);
    else setOpen(false);
  }
  function patchDraft(patch: TaskPatch) {
    Object.keys(patch).forEach((key) => editedFields.current.add(key));
    setDraft((current) => ({ ...current, ...patch }));
    setSaved(false);
    setSaveError(null);
  }
  function patchDraftSchedule(patch: Partial<Schedule>) {
    Object.keys(patch).forEach((key) => editedFields.current.add(`schedule.${key}`));
    setDraft((current) => ({ ...current, schedule: { ...current.schedule, ...patch } }));
    setSaved(false);
    setSaveError(null);
  }
  async function saveDraft(closeAfterSave = false) {
    if (saving || !dirty || blocked) return;
    setConfirmLeave(false);
    const parsedTimes = timeDraft === null ? { times: draft.schedule.times, error: null } : parseTimes(timeDraft);
    if (!draft.name.trim()) { setSaveError("请填写任务名称"); return; }
    if (parsedTimes.error) { setSaveError("请检查执行时间格式"); return; }
    if (!parsedTimes.times.length) { setSaveError("请至少设置一个执行时间"); return; }
    if (!draft.schedule.weekdays.length) { setSaveError("请至少选择一天"); return; }
    if (draft.kind === "zepp-step") {
      const errors = stepErrors(stepSettingsOf(draft as unknown as Record<string, unknown>));
      if (errors.length) { setSaveError(errors[0]); return; }
    }
    setSaving(true);
    setSaveError(null);
    try {
      const savedDraft = { ...draft, name: draft.name.trim(), schedule: { ...draft.schedule, times: parsedTimes.times } };
      const ok = await onCommit(savedDraft);
      if (!ok) { setSaveError("保存失败，修改仍然保留，请重试。"); return; }
      setDraft(savedDraft);
      setTimeDraft(null);
      baseline.current = JSON.stringify(savedDraft);
      baselineTask.current = structuredClone(savedDraft);
      editedFields.current.clear();
      setSaved(true);
      if (closeAfterSave) setOpen(false);
    } catch {
      setSaveError("保存失败，修改仍然保留，请重试。");
    } finally {
      setSaving(false);
    }
  }
  async function restoreTask() {
    if (restoring) return;
    setRestoring(true);
    try {
      await onCommit({ ...task, enabled: true });
    } finally {
      setRestoring(false);
    }
  }
  function discardDraft() {
    setDraft(structuredClone(task));
    setTimeDraft(null);
    baseline.current = JSON.stringify(task);
    baselineTask.current = structuredClone(task);
    editedFields.current.clear();
    setConfirmLeave(false);
    setOpen(false);
  }
  const [intervalHours, setIntervalHours] = useState(4);
  /** 解除授权的两段式确认：解绑会连同浏览器里的登录会话一起删掉 */
  const [unbindArmed, tapUnbind] = useTwoStep<string>();
  /** 「由云端执行」正在处理：开关先停住，免得连点两次、上传两遍 */
  const [cloudBusy, setCloudBusy] = useState<"on" | "off" | null>(null);
  /** 上一次开关没成时后端给的原因。留在卡片上，不像 toast 那样一闪而过 */
  const [cloudError, setCloudError] = useState<string | null>(null);
  const [locationAction, setLocationAction] = useState<LocationAction | null>(null);
  /** 切换云端时套餐名额不足：展示当前占用与可选处理（管理名额 / 升级会员 / 继续本地执行） */
  const [quota, setQuota] = useState<CloudQuotaError | null>(null);
  const manual = task.kind === "manual-checkin" ? task : null;
  const target = manual && candidates.find((s) => s.id === manual.site);
  const day = useLocalDay(task.kind === "daily-checkin" ? "Asia/Shanghai" : undefined);
  const confirmed = manual?.confirmed_day === day;
  const [confirming, setConfirming] = useState(false);
  const [previewing, setPreviewing] = useState(false);

  async function preview() {
    setPreviewing(true);
    try {
      onNotify(await api.previewCheckin(task.id));
    } catch (e) {
      onNotify("只读查询失败，未提交签到。" + String(e), "error");
    } finally {
      setPreviewing(false);
    }
  }

  async function confirmToday() {
    if (!onConfirmManual || confirming || confirmed) return;
    setConfirming(true);
    try {
      await onConfirmManual(task.id, day);
    } catch (e) {
      onNotify("确认失败，请刷新任务后核对。" + String(e), "error");
    } finally {
      setConfirming(false);
    }
  }

  const checkin = task.kind === "site-checkin" ? task : null;
  const auth = checkin ? checkinAuth(checkin, connections) : null;
  const site = checkin ? templates.find((t) => t.id === checkin.template) : undefined;
  const siteLabel = site?.label ?? checkin?.template ?? "";
  const bound = auth && auth.state !== "unbound" ? auth.connection : null;
  const methodLabel = bound
    ? (site?.methods.find((m) => m.id === bound.login_method)?.label ?? bound.login_method)
    : "";
  // 刷步看绑定的账号是否可用，签到看站点授权是否可用
  const zeppLabel = task.kind === "zepp-step" ? zeppAccountLabel(task, accounts) : "";
  const zeppResult = task.kind === "zepp-step" ? zeppResultAccount(task, accounts) : undefined;
  const canRun = task.cloud ? task.enabled : taskCanRun(task, accounts, connections);
  const blockReason = task.cloud
    ? task.enabled ? null : "任务已暂停"
    : runBlockReason(task, accounts, connections);
  const needsAuth = auth !== null && auth.state !== "bound";
  const cloudOn = task.cloud;
  const claiming = task.kind === "daily-checkin" && task.site === "agentrouter-claim";
  const auditing = task.kind === "daily-checkin" && task.site === "agentrouter";
  const { siteAudit, pending } = siteVerification(task, auth);
  const progress = bound?.verification?.first_day
    ? "已验证 1 天 · 重启 TimerBox 后请在另一天再执行一次"
    : "待验证 · 请先单独执行，跨日并重启验证后开始定时";
  const cloudReason = cloudBlockReason(task, accounts, tasks, templates) ??
    (!cloudOn && needsAuth ? "请先绑定有效的站点账号，再切换到云端" : pending ? "请先在本机完成两个签到日和重启验证" : null);
  // AgentRouter 暂停新增云端任务，已托管的任务仍要能切回本地。
  const hideCloud = !cloudOn && (claiming || auditing || checkin?.template === "agentrouter.daily-login");
  const cloudOffered = cloudOn || (!hideCloud && cloudReason === null);

  const waiting = Boolean(cloud && !cloud.cloud);
  const switching = cloudBusy !== null;
  const locked = handingOff || switching || waiting || cloud?.busy || !onSetCloud;
  const uploadHint = claiming ? "加密上传站内密码和个人令牌" : task.kind === "daily-checkin" ? "加密上传该账号的访问令牌" : checkin ? "加密上传站点登录会话" : "加密上传 Zepp 账号和密码";

  /** 开关「由云端执行」。后端给的原因原样留在卡片上：toast 一闪而过，来不及读 */
  async function setCloud(enabled: boolean) {
    if (!onSetCloud || cloudBusy !== null) return;
    setCloudError(null);
    setCloudBusy(enabled ? "on" : "off");
    try {
      await onSetCloud(task, enabled);
    } catch (e) {
      const q = typeof e === "object" && e !== null && "quota" in e ? (e as { quota?: CloudQuotaError }).quota : undefined;
      if (q) {
        setQuota(q);
        setCloudError(null);
      } else {
        setCloudError(typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
      }
    } finally {
      setCloudBusy(null);
    }
  }

  function requestLocation(enabled: boolean) {
    if (open && dirty) {
      setSaveError("请先保存修改或恢复原设置，再切换执行位置");
      return;
    }
    if (locked || enabled === cloudOn || !cloudOffered) return;
    if (!enabled) setLocationAction("local");
    else if (cloud) setLocationAction("enable");
    else void setCloud(true);
  }

  const [sending, setSending] = useState(false);
  /** 手动执行被最小间隔拦住时的二次确认文案；非 null 即弹出确认框 */
  const [gapBlock, setGapBlock] = useState<string | null>(null);
  function run() {
    if (task.cloud && cloud && !cloud.cloud?.paired) setLocationAction("run");
    else void submitRun();
  }

  async function submitRun(force = false) {
    if (sending || handingOff || switching || running || !canRun) return;
    setSending(true);
    try {
      // 本地刷步任务先问一句会不会被最小间隔拦住：拦住就弹确认，不直接跑
      if (!force && !task.cloud && task.kind === "zepp-step") {
        try {
          const blocked = await api.zeppMinGapBlock(task.id);
          if (blocked) {
            setGapBlock(blocked);
            return;
          }
        } catch {
          // 预检失败不挡执行：后端 run_zepp 执行前还会再判一次
        }
      }
      await onRun(force);
    } finally {
      setSending(false);
    }
  }

  /** 快速填充也会替换尚未提交的批量输入，避免保存时又被旧文本覆盖。 */
  function setTimes(times: string[]) {
    setTimeDraft(null);
    patchDraftSchedule({ times });
  }

  function fillInterval() {
    const step = intervalHours * 60;
    const out: string[] = [];
    for (let m = 8 * 60; m <= 22 * 60; m += step) {
      out.push(
        `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`
      );
    }
    setTimes(out);
    onNotify(`已按每 ${intervalHours} 小时填充 ${out.length} 个时间点`);
  }

  const weekdayText = formatWeekdays(task.schedule.weekdays);
  const jitterText = task.schedule.jitter_mins > 0 ? `随机延迟 0–${task.schedule.jitter_mins} 分钟` : "准点";
  const timeText = task.schedule.times.join(" / ");
  const { previousAccount, accountChanged, info, useCloudResult, summary, attention, uncertain: pendingResult,
    acknowledged = false } =
    resultState ?? taskResult(task, record, snapshot, task.kind === "daily-checkin" ? task.name :
      task.kind === "zepp-step" ? zeppResult : bound?.account_label, day);
  const isRunning = running && runningTaskId === task.id;

  const cloudPending = task.cloud && (info.busy || sending);
  const blocked = switching || handingOff || isRunning || cloudPending;
  const inFlight = blocked || sending;
  const receiptId = useCloudResult ? snapshot?.run?.id : record?.id;
  const previousReceipt = useRef(receiptId);
  const [fresh, setFresh] = useState(false);
  useEffect(() => {
    if (inFlight || !receiptId || previousReceipt.current === receiptId) return;
    previousReceipt.current = receiptId;
    setFresh(true);
    const timer = window.setTimeout(() => setFresh(false), 2200);
    return () => { window.clearTimeout(timer); setFresh(false); };
  }, [receiptId, inFlight]);
  const brandId = manual ? manual.site
    : task.kind === "zepp-step" ? "zepp-step"
    : checkin ? checkin.template
    : task.kind === "daily-checkin" ? task.site
    : undefined;
  const brand = siteBrand(brandId);
  const Tile = manual ? Bell : task.kind === "zepp-step" ? Footprints : checkin ? KeyRound : Gift;
  const next = handingOff ? "交接中" : !task.enabled ? "已暂停" : !timeText ? "未设时间"
    : task.cloud ? nextCloudTime(snapshot?.task?.next_run_at) : needsAuth ? "待授权" : pending ? "待验证"
    : status?.next_run.split("（")[0] || "计算中…";
  const outcome = record?.checkin?.outcome;
  const uncertain = !manual && !needsAuth && pendingResult && !acknowledged;
  const notice = handingOff ? "等待同步" : switching ? "正在切换" : isRunning || sending ? "执行中…"
    : needsAuth ? (auth.state === "reauth" ? "需重新授权" : "待授权") : status?.has_retry ? "待重试"
    : manual ? confirmed ? "今日已手动确认" : "待手动签到" : pending ? progress.split(" · ")[0] : blockReason;
  const [headline, ...rest] = summary.split(" · ");
  const tone = notice || attention ? "warn" : !useCloudResult && !accountChanged && record &&
    (outcome ? checkinTone(outcome) === "ok" : record.success && record.results.every(r => r.cloud_step != null)) ? "ok" : "";
  const resultTime = useCloudResult ? displayTime(info.at) : record?.time.slice(5, 16);
  const context = useCloudResult ? info.retry : rest.join(" · ");
  const shortTime = task.schedule.times.length > 1 ? task.schedule.times.length + " 个时点" : timeText;
  const currentResult = tone === "ok" && record && !record.failed && (record.checkin?.business_day || record.time.slice(0, 10)) === day ? record : null;
  const balance = currentResult?.checkin?.balance;
  const reward = outcome?.code === "checked-in" && !balance?.delayed ? balance?.reward : null;
  const steps = currentResult?.results.length === 1 ? currentResult.results[0].cloud_step : null;
  const resultLabel = reward && reward.amount > 0 && reward.amount <= Number.MAX_SAFE_INTEGER ? "+" + reward.amount + " " + reward.unit
    : tone === "ok" && !record?.failed && context.includes("本次净增") ? context.split(" · ").find(text => text.includes("本次净增"))
    : steps != null ? steps.toLocaleString("zh-CN") + " 步" : notice || headline;
  const account = bound?.account_label || target?.label || (task.kind === "zepp-step" ? zeppLabel : "") || siteLabel || (claiming ? "自动领取" : auditing ? "只核验到账" : KIND_LABEL[task.kind]);

  // 刷步设备状态：首次成功后显示绑定的设备，没绑上时明确提示
  const deviceStatus = task.kind === "zepp-step"
    ? zeppDeviceStatus(useCloudResult ? undefined : record, useCloudResult ? info.detail : undefined)
    : { state: "unknown" as const };
  const deviceLine = task.kind === "zepp-step" && deviceStatus.state !== "unknown" ? (
    deviceStatus.state === "bound" ? (
      <p className="zepp-device-line">
        <span>设备：{deviceStatus.device || "测试设备"}</span>
        <span className="zepp-badge">已绑定</span>
        {deviceStatus.autoBound && <span>本次自动绑定</span>}
      </p>
    ) : (
      <p className="zepp-device-line unbound">
        <span>设备：未绑定</span>
        <span>微信运动不会同步，请检查自动绑定设置或重新执行</span>
      </p>
    )
  ) : null;
  const zeppAftercare = task.kind === "zepp-step" && (record || useCloudResult) ? (
    <p className="zepp-aftercare">
      步数写入成功但微信运动还没收到？请确认 Zepp Life App「我的 → 第三方接入」里已开启微信。
    </p>
  ) : null;

  const result = (open || receipt?.selected) && (
    <div className="drawer-result">
      <strong className={tone}>{notice || (record && record.results.length > 1 ? summary : headline)}</strong>
      {acknowledged && <p className="receipt-time">已核对 · 这一天的结果你已确认，不再计入待处理</p>}
      {task.kind === "zepp-step" && task.enabled && timeText && (
        <StepCompact
          settings={stepSettingsOf(task as unknown as Record<string, unknown>)}
          schedule={task.schedule}
          taskId={task.id}
          current={latestCurrent(record)}
        />
      )}
      {notice && <p>{pending ? progress : handingOff ? "等待交接回执，确认前本机暂停执行" : summary}</p>}
      {uncertain && <p className="hint">后台会自动核对站点状态，确认已签到后会自动更新，无需手动操作。</p>}
      {useCloudResult && (
        <p>
          {resultTime} {info.retry} {info.detail}
        </p>
      )}
      {record && (
        <>
          <p className="receipt-time">
            {useCloudResult ? "上一条日志 · " : accountChanged ? "历史账号 · " : ""}
            {record.time} · {record.trigger} {previousAccount !== task.name && previousAccount}
          </p>
          {record.checkin ? (
            <>
              <div className="receipt-readings">
                {balanceText(record.checkin, true)
                  .split(" · ")
                  .filter(Boolean)
                  .map((text, i) => (
                    <span key={i}>{text}</span>
                  ))}
              </div>
              <p>{checkinDetail(record.checkin.outcome)}</p>
            </>
          ) : (
            record.results.map((r, i) => (
              <div key={i} className="receipt-account">
                {record.results.length > 1 && <b>{r.user}</b>}
                {!uncertainStep(r) && (
                  <div className="receipt-readings">
                    {stepText(r, true)
                      .split(" · ")
                      .filter(Boolean)
                      .map((text, n) => (
                        <span key={n}>{text}</span>
                      ))}
                  </div>
                )}
                <p>{r.message}</p>
              </div>
            ))
          )}
          {deviceLine}
          {zeppAftercare}
          {onViewLog && (
            <button
              className="btn btn-ghost btn-sm"
              onClick={() => {
                if (open && dirty) {
                  setSaveError("请先保存修改，再查看日志");
                  return;
                }
                if (open) setOpen(false);
                onViewLog(record.id);
              }}
            >
              查看执行日志
            </button>
          )}
        </>
      )}
      {!record && useCloudResult && (
        <>
          {deviceLine}
          {zeppAftercare}
        </>
      )}
    </div>
  );

  const schedule = timeDraft === null ? draft.schedule : { ...draft.schedule, times: parseTimes(timeDraft).times };
  const timezone = snapshot?.task?.timezone || (task.kind === "daily-checkin" ? "Asia/Shanghai" : undefined);
  const settings = open && draft.kind === "zepp-step" ? stepSettingsOf({ ...draft }) : undefined;
  const changes: [string, string][] = [];
  if (open && dirty) {
    function diff(label: string, from: string, to: string) {
      if (from !== to) changes.push([label, from + " → " + to]);
    }
    diff("名称", task.name, draft.name);
    diff("执行时间", timeText, schedule.times.join(" / ") || "待填写");
    diff("重复", weekdayText, formatWeekdays(schedule.weekdays));
    diff("延迟", task.schedule.jitter_mins + " 分钟", schedule.jitter_mins + " 分钟");
    diff("状态", task.enabled ? "启用" : "暂停", draft.enabled ? "启用" : "暂停");
    if (draft.kind === "zepp-step" && task.kind === "zepp-step") {
      diff("账号", zeppLabel, zeppAccountLabel(draft, accounts));
      if (JSON.stringify(stepSettingsOf({ ...task })) !== JSON.stringify(settings))
        changes.push(["步数设置", stepModeLabel(draft.step_mode) + " · 已调整"]);
    }
  }
  return (
    <div className="task" data-task-id={task.id} data-feedback={inFlight ? "busy" : fresh ? tone : undefined}>
      <div className="task-head">
        <div className="task-identity">
          {brand ? <SiteLogo brand={brand} /> : <span className={"task-tile tile-" + task.kind} aria-hidden="true"><Tile size={19} /></span>}
          <div className="task-main">
            <button className="task-name" onClick={() => setOpen(true)}>{task.name || KIND_LABEL[task.kind]}</button>
            <div className="task-tags">
              {hideCloud ? <span>本地</span> : <div className="task-location">
                <button type="button" aria-pressed={cloudOn} disabled={locked || blocked || !cloudOffered}
                  title={cloudOn ? "切回本地执行" : cloudReason ?? "切换到云端，将" + uploadHint}
                  onClick={() => requestLocation(!cloudOn)}>
                  {handingOff || switching ? <><span className="spinner" aria-hidden="true"/>交接中</> : <>{cloudOn ? <Cloud size={13} aria-hidden="true" /> : <Monitor size={13} aria-hidden="true" />}{cloudOn ? "云端" : "本地"}</>}
                  {cloudOffered && <ChevronDown size={11} aria-hidden="true" />}
                </button>
              </div>}
              {account !== "后台自动签到" && <span>{account}</span>}
            </div>
          </div>
        </div>
        <button className="task-meta" title={[weekdayText, timeText, jitterText].join(" · ")} onClick={showSchedule}>
          <strong>{next}</strong>
          {task.enabled && <span>{timeText ? weekdayText + " · " + (task.schedule.times.length > 1 ? shortTime : task.schedule.jitter_mins ? "随机延迟" : "准点") : "未设置时间"}</span>}
        </button>
        <button className="task-result" aria-expanded={receipt?.selected} title={"查看执行回执 · " + summary} onClick={receipt?.toggle ?? (() => setOpen(true))}>
          <strong aria-live="polite" className={inFlight ? "" : tone}>{inFlight ? <span className="spinner" aria-hidden="true" /> : tone === "ok" ? <CircleCheck size={14} aria-hidden="true" /> : tone === "warn" ? <CircleAlert size={14} aria-hidden="true" /> : <History size={14} aria-hidden="true" />}{resultLabel}</strong>
          <span>{resultTime || (!task.enabled ? "已暂停" : context || "查看详情")}</span>
        </button>
        <div className="task-actions">
          {handingOff || cloudPending || (uncertain && !auditing && !siteAudit) ? (
            <button className="btn btn-ghost btn-sm" onClick={() => setOpen(true)}>{uncertain ? "查看结果" : "查看进度"}</button>
          ) : !task.enabled && !needsAuth ? (            <button className="btn btn-ghost btn-sm" disabled={blocked || restoring} onClick={() => { void restoreTask(); }}>
              {restoring ? "恢复中…" : "恢复"}
            </button>
          ) : manual ? (
            <button type="button" className="btn btn-ghost btn-sm" disabled={!target || !task.enabled || task.cloud}
              onClick={() => {
                if (!target) return;
                setOpen(true);
                const opening = target.id === "workbuddy" ? api.openWorkbuddy() : openUrl(target.origin);
                void opening.catch((e) => onNotify("打开失败，请手动进入。" + String(e), "error"));
              }}
              title={target?.note}>去签到</button>
          ) : checkin && needsAuth ? (
            <button
              className="btn btn-ghost btn-sm"
              onClick={() => onBind?.(checkin, auth.state === "reauth" ? "reauth" : "bind")}
              disabled={binding}
              title={
                auth.state === "reauth"
                  ? "站点登录已失效。重新登录成同一个账号后，任务自动恢复"
                  : "在专用浏览器窗口里登录站点账号"
              }
            >
              {binding ? (
                <span className="spinner" aria-hidden="true" />
              ) : (
                <KeyRound size={14} aria-hidden="true" />
              )}
              {auth.state === "reauth" ? "重新授权" : "绑定账号"}
            </button>
          ) : (
            <button
              className="btn btn-ghost btn-sm"
              onClick={run}
              disabled={handingOff || sending || running || previewing || !canRun || switching || (task.cloud && waiting)}
              title={
                isRunning
                  ? "正在执行这个任务"
                  : running
                    ? "有任务正在执行，请稍候"
                    : blockReason ?? "立即执行这个任务"
              }
            >
              {isRunning || sending ? (
                <span className="spinner" aria-hidden="true" />
              ) : (
                <Play size={14} aria-hidden="true" />
              )}
              {isRunning || sending ? "执行中…" : "执行"}
            </button>
          )}
          <button className="icon-btn expand-task" title="任务详情与设置" aria-label={"查看详情与设置 " + task.name}
            aria-haspopup="dialog" aria-expanded={open} onClick={() => { setOpen(true); setMenu(true); }}>
            <Ellipsis size={18} aria-hidden="true" />
          </button>
        </div>
      </div>
      {switching && <p className="hint location-feedback" role="status"><span className="spinner" />
        {cloudBusy === "on" ? "正在" + uploadHint + "…" : "正在切回本地…"}</p>}
      {handingOff && <p className="hint location-feedback" role="status">执行位置等待同步，确认前本机暂停执行
        {cloud?.cloud?.paired && <button className="btn btn-sm btn-ghost" disabled={cloud.busy} onClick={cloud.sync}>重新同步</button>}
      </p>}
      {!open && !handingOff && cloudError && <p className="hint location-feedback task-cloud-error" role="alert">{cloudError}</p>}
      {receipt?.selected && !open && <Receipt control={receipt} title={task.name || KIND_LABEL[task.kind]}
        subtitle={[account, cloudOn ? "云端执行" : "本地执行", next].join(" · ")} onDetails={() => setOpen(true)}>
        {result}
      </Receipt>}
      {open && !locationAction && (
        <BaseDialog
          className={"ed-dialog plan-drawer" + (quick ? " compact" : "")}
          aria-label={quick ? "调整执行计划" : "编辑任务"}
          blocked={saving}
          style={
            quick
              ? { left: "clamp(12px, " + anchor.left + "px, 100vw - 412px)", top: "clamp(12px, " + anchor.top + "px, 100dvh - 420px)" }
              : undefined
          }
          onKeyDown={(e) => {
            if (quick && e.key === "Enter" && e.target instanceof HTMLInputElement) {
              e.preventDefault();
              void saveDraft(true);
            }
          }}
          onDismiss={() => {
            if (menu) setMenu(false);
            else if (see) setSee(false);
            else dismissDrawer();
          }}
        >
          <div
            className={"ed-box " + (quick ? "ed-quick" : "ed-full")}
            onMouseDown={(e) => {
              if (!(e.target as HTMLElement).closest(".ed-options")) setMenu(false);
            }}
          >
            <header>
              <Logo app={{ id: siteOf(task) }} />
              <div className="ed-identity">
                {quick ? (
                  <h3>{task.name}</h3>
                ) : (
                  <input
                    className="drawer-name"
                    value={draft.name}
                    aria-label="任务名称"
                    maxLength={100}
                    disabled={saving || blocked}
                    onChange={(e) => patchDraft({ name: e.target.value })}
                  />
                )}
                <small>
                  {quick ? "调整执行计划" : KIND_LABEL[task.kind]} ·{" "}
                  {quick ? (cloudOn ? "云端" : "本地") : account === KIND_LABEL[task.kind] ? "编辑任务" : account}
                </small>
              </div>
              <span className="push" />
              {!quick && (
                <>
                  {cloudOffered ? (
                    <div className="ed-location">
                      {[false, true].map((remote) => (
                        <button
                          key={String(remote)}
                          disabled={locked || saving || blocked}
                          aria-pressed={cloudOn === remote}
                          onClick={() => requestLocation(remote)}
                        >
                          {remote ? <Cloud /> : <Monitor />}
                          {remote ? "云端" : "本地"}
                        </button>
                      ))}
                    </div>
                  ) : (
                    <small>
                      <Monitor size={15} />
                      本地执行
                    </small>
                  )}
                  <div
                    className="ed-options"
                    onBlur={(e) => {
                      if (!e.currentTarget.contains(e.relatedTarget)) setMenu(false);
                    }}
                  >
                    <button className="ed-icon" aria-label="更多操作" aria-expanded={menu} onClick={() => setMenu(!menu)}>
                      <Ellipsis />
                    </button>
                    {menu && (
                      <div className="ed-menu">
                        <button
                          disabled={blocked || saving}
                          onClick={() => {
                            patchDraft({ enabled: !draft.enabled });
                            setMenu(false);
                          }}
                        >
                          {draft.enabled ? "暂停任务" : "启用任务"}
                        </button>
                        {onCopy && (
                          <button
                            disabled={blocked || saving}
                            onClick={() => {
                              setMenu(false);
                              if (dirty) {
                                setSaveError("请先保存修改，再复制任务");
                                return;
                              }
                              setOpen(false);
                              onCopy(task);
                            }}
                          >
                            <Copy />
                            复制任务
                          </button>
                        )}
                        <button
                          className="ed-danger"
                          disabled={blocked || saving}
                          title={removeArmed ? "确认删除任务" : "删除任务"}
                          onClick={onRemove}
                        >
                          <Trash2 />
                          {removeArmed ? "确认删除" : "删除任务"}
                        </button>
                      </div>
                    )}
                  </div>
                </>
              )}
              <div className="drawer-title">
                <button className="ed-icon" disabled={saving} aria-label="关闭" onClick={dismissDrawer}>
                  <X />
                </button>
              </div>
            </header>
            <EditorSummary
              schedule={schedule}
              enabled={draft.enabled}
              cloud={cloudOn}
              timezone={timezone}
              quick={quick}
              see={see}
              toggle={() => setSee(!see)}
            />
            <div className={quick ? "ed-quick-body" : see ? "ed-layout see" : "ed-layout"}>
              <div className="ed-body">
                <fieldset className="task-body" disabled={blocked || saving}>
                  {!quick && (
                    <>
                      {bound?.verification?.verified_day && !needsAuth && (
                        <p className="hint">
                          {siteLabel} · 本机已验证 · {bound.verification.verified_day}
                        </p>
                      )}
                      {task.kind === "daily-checkin" && onEditAuth && (
                        <div className="ed-account">
                          <KeyRound size={16} />
                          账号授权
                          <button
                            className="ed-link push"
                            onClick={() => {
                              if (dirty) {
                                setSaveError("请先保存修改，再更新授权");
                                return;
                              }
                              if (cloudOn) {
                                requestLocation(false);
                                return;
                              }
                              setOpen(false);
                              onEditAuth(task);
                            }}
                          >
                            {cloudOn ? "切回本地后更新授权" : "更新授权"}
                          </button>
                        </div>
                      )}
                      {task.kind === "daily-checkin" && (
                        <p className="hint">
                          {claiming
                            ? "按北京时间核对流水，未到账时自动登录领取。"
                            : auditing
                              ? "仅核对今日签到流水和余额，不代领。"
                              : "后台查询今日状态，未签才领取。"}
                          {!claiming && !hideCloud && "云端按北京时间执行。"}
                        </p>
                      )}
                      {manual && (
                        <div className="field">
                          <span>人工确认</span>
                          <div className="field-row">
                            <button
                              type="button"
                              className="btn btn-ghost btn-sm"
                              onClick={() => void onRun()}
                              disabled={!canRun || running || confirmed}
                            >
                              测试提醒
                            </button>
                            <button
                              type="button"
                              className="btn btn-primary btn-sm"
                              onClick={() => void confirmToday()}
                              disabled={!canRun || !target || confirming || confirmed || !onConfirmManual}
                            >
                              {confirmed ? "今日已手动确认" : "我已完成今日签到"}
                            </button>
                          </div>
                          <p className="hint">
                            {target?.note} 确认只记录本机日期，不核验到账。{manual.confirmed_day && " 上次确认 " + manual.confirmed_day}
                          </p>
                        </div>
                      )}
                      {checkin && (
                        <div className="field">
                          <span>站点账号</span>
                          {auth?.state === "bound" ? (
                            <div className="field-row">
                              <span>
                                {siteLabel} · {auth.connection.account_label}
                              </span>
                              <span className="muted">{siteAudit ? "站内登录 · 仅定时核验到账" : "通过 " + methodLabel + " 登录"}</span>
                              {!task.cloud && site?.id === "agentrouter.daily-login" && onBind && (
                                <button
                                  type="button"
                                  className="btn btn-ghost btn-sm"
                                  disabled={running || binding || previewing}
                                  onClick={() => {
                                    if (!dirty) {
                                      setOpen(false);
                                      onBind(checkin, "reauth");
                                    } else setSaveError("请先保存修改，再重新登录");
                                  }}
                                >
                                  重新登录并核对
                                </button>
                              )}
                              {!task.cloud && site && ("Click" in site.action || site.id === "agentrouter.daily-login") && (
                                <button
                                  type="button"
                                  className="btn btn-ghost btn-sm"
                                  onClick={() => void preview()}
                                  disabled={running || binding || previewing}
                                  title="仅查询当前账号，不提交签到，不计入验收"
                                >
                                  {previewing ? "正在查询…" : "只查今日状态"}
                                </button>
                              )}
                              <button
                                className={unbindArmed ? "btn btn-danger btn-sm" : "btn btn-ghost btn-sm"}
                                aria-pressed={unbindArmed !== null}
                                onClick={() => {
                                  const tap = tapUnbind(checkin.id);
                                  if (tap === "confirm") onUnbind?.(checkin);
                                  if (tap === "arm") {
                                    onNotify("再点一次以确认解除授权：浏览器里的站点登录会一并清除，任务保留");
                                  }
                                }}
                              >
                                {unbindArmed ? "确认解除授权" : "解除授权"}
                              </button>
                            </div>
                          ) : (
                            <div className="field-row">
                              <span className="muted">{auth?.state === "reauth" ? "站点登录已过期" : "还没有可用的站点授权"}</span>
                              {onBind && !cloudOn && (
                                <button
                                  className="ed-link"
                                  disabled={running || binding}
                                  onClick={() => {
                                    if (dirty) {
                                      setSaveError("请先保存修改，再绑定账号");
                                      return;
                                    }
                                    setOpen(false);
                                    onBind(checkin, auth?.state === "reauth" ? "reauth" : "bind");
                                  }}
                                >
                                  {auth?.state === "reauth" ? "重新授权" : "绑定账号"}
                                </button>
                              )}
                            </div>
                          )}
                        </div>
                      )}

                      {task.kind === "zepp-step" && (
                        <label className="field">
                          <span>执行账号</span>
                          <select
                            className="drawer-account"
                            aria-label="执行账号"
                            value={draft.kind === "zepp-step" ? draft.account_id : task.account_id}
                            disabled={task.cloud}
                            onChange={(e) => patchDraft({ account_id: e.target.value })}
                          >
                            {draft.kind === "zepp-step" && (!draft.account_id || !accounts.some((a) => a.id === draft.account_id)) && (
                              <option value="">{draft.account_id ? "账号已不存在，请重新选择" : "请选择账号"}</option>
                            )}
                            {accounts.map((a) => (
                              <option key={a.id} value={a.id}>
                                {maskUser(a.user)}
                                {a.enabled ? "" : "（已停用）"}
                              </option>
                            ))}
                          </select>
                          {task.cloud && <span className="hint">由云端执行的任务不能直接换绑账号，请先切回本机再改。</span>}
                        </label>
                      )}

                      {checkin && (
                        <p className="hint">
                          签到在后台浏览器里完成，沿用你绑定时登录的站点会话。遇到验证码、授权过期或账号不一致时，
                          任务会暂停并提醒你重新授权；结果不明的那次不会重复提交。
                        </p>
                      )}
                    </>
                  )}
                  {!quick && settings && (
                    <section>
                      <h4>
                        <Footprints />
                        步数目标
                        <button className="ed-link push" onClick={customize}>
                          自定义
                          <ChevronRight size={14} />
                        </button>
                      </h4>
                      <StepTarget currentStep={settings} updateStep={patchDraft} custom={customize} />
                    </section>
                  )}
                  <Times
                    value={timeDraft ?? draft.schedule.times.join(" ")}
                    onInput={(value) => {
                      setTimeDraft(value === draft.schedule.times.join(" ") ? null : value);
                      setSaved(false);
                      setSaveError(null);
                    }}
                    onChange={setTimes}
                  />
                  <section>
                    <h4>
                      <CalendarDays />
                      重复
                    </h4>
                    <WeekdayPicker value={draft.schedule.weekdays} onChange={(weekdays) => patchDraftSchedule({ weekdays })} />
                  </section>
                  {!quick && (
                    <>
                      {draft.kind === "zepp-step" && (
                        <details ref={stepDetails}>
                          <summary>高级步数设置 · {stepModeLabel(draft.step_mode)}</summary>
                          <ZeppFields
                            spec={draft}
                            schedule={schedule}
                            taskId={task.id}
                            current={latestCurrent(record)}
                            onChange={patchDraft}
                            onCommit={() => {}}
                          />
                        </details>
                      )}
                      <details>
                        <summary>
                          <Settings2 size={15} />
                          更多设置 · {draft.schedule.jitter_mins ? "随机延迟 " + draft.schedule.jitter_mins + " 分钟" : "准点"}
                        </summary>
                        <RandomDelay value={draft.schedule.jitter_mins} onChange={(jitter_mins) => patchDraftSchedule({ jitter_mins })} />
                        <IntervalFill hours={intervalHours} onHours={setIntervalHours} onFill={fillInterval} />

                        {!hideCloud && (
                          <CloudField
                            taskId={task.id}
                            checkin={checkin !== null}
                            offered={cloudOffered}
                            on={cloudOn}
                            busy={handingOff ? "off" : cloudBusy}
                            reason={cloudReason}
                            cred={cloud?.cloud?.creds.find((cred) => cred.task_id === task.id)}
                            onToggle={requestLocation}
                            disabled={locked}
                            onRetry={cloud?.retryCreds}
                          />
                        )}
                      </details>
                    </>
                  )}
                </fieldset>
                {!quick && (
                  <details open={uncertain || handingOff || cloudPending}>
                    <summary>执行回执</summary>
                    {result}
                  </details>
                )}
              </div>
              {!quick && (
                <Preview
                  kind={draft.kind}
                  enabled={draft.enabled}
                  siteId={siteOf(draft)}
                  cloud={cloudOn}
                  timezone={timezone}
                  schedule={schedule}
                  taskId={draft.id}
                  step={settings}
                  changes={changes}
                  restore={() => setOpen(true)}
                />
              )}
            </div>
            <footer>
              {quick ? (
                <button className="ed-link" onClick={() => setQuick(false)}>
                  完整设置
                  <ChevronRight size={14} />
                </button>
              ) : (
                <label className="ed-switch">
                  <span className="switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label={"启用任务 " + task.name}
                      checked={draft.enabled}
                      disabled={blocked || saving}
                      onChange={(e) => patchDraft({ enabled: e.target.checked })}
                    />
                    <span className="track" />
                  </span>
                  {draft.enabled ? "已启用" : "已暂停"}
                </label>
              )}
              {saveError || cloudError ? (
                <small className="ed-warn task-save-error" role="alert">
                  {saveError || cloudError}
                </small>
              ) : (
                !quick && (
                  <small className={saved && !dirty ? "task-save-status is-saved" : "task-save-status"} role="status">
                    {saving
                      ? "正在保存…"
                      : dirty && changes.length
                        ? changes.length + " 项修改待保存"
                        : dirty
                          ? "有未保存的修改"
                          : "已保存"}
                  </small>
                )
              )}
              <span className="push" />
              {!quick && dirty && (
                <button className="ed-link ed-undo" disabled={saving} onClick={() => setOpen(true)}>
                  恢复原设置
                </button>
              )}
              {!quick && (
                <button className="btn btn-ghost" disabled={saving} onClick={dismissDrawer}>
                  {dirty ? "取消" : "关闭"}
                </button>
              )}
              <button className="btn btn-primary" disabled={saving || !dirty || blocked} onClick={() => void saveDraft(quick)}>
                {saving ? "保存中…" : "保存修改"}
              </button>
            </footer>
          </div>
        </BaseDialog>
      )}
      {confirmLeave && <BaseDialog className="task-unsaved-dialog" aria-label="尚有未保存的修改" onDismiss={() => setConfirmLeave(false)} blocked={saving}>
        <h2>尚有未保存的修改</h2>
        <p>保存后，新的设置才会生效。</p>
        <div className="modal-actions">
          <button type="button" className="btn btn-ghost" disabled={saving} onClick={() => setConfirmLeave(false)}>继续编辑</button>
          <button type="button" className="btn btn-ghost" disabled={saving} onClick={discardDraft}>放弃修改</button>
          <button type="button" className="btn btn-primary" disabled={saving || blocked} onClick={() => void saveDraft(true)}>保存并关闭</button>
        </div>
      </BaseDialog>}

      {locationAction && (
        <LocationDialog
          action={locationAction}
          task={task}
          cloud={cloud}
          onNotice={(text) => onNotify(text)}
          onCancel={() => setLocationAction(null)}
          onContinue={() => {
            const action = locationAction;
            setLocationAction(null);
            // 返回 Promise：注册赠礼提示要等切换云端（及其提示）完成后再出现
            return action === "run" ? submitRun() : setCloud(action === "enable");
          }}
        />
      )}
      {quota && (
        <QuotaDialog
          task={task}
          quota={quota}
          onClose={() => setQuota(null)}
          onManage={() => {
            setQuota(null);
            setLocationAction(null);
            onViewCloud?.(task);
          }}
          onUpgrade={onUpgrade ? () => {
            setQuota(null);
            setLocationAction(null);
            onUpgrade(task);
          } : undefined}
        />
      )}
      {gapBlock && <BaseDialog className="task-gap-dialog" aria-label="距上次执行不足最小间隔" onDismiss={() => setGapBlock(null)} blocked={sending}>
        <h2>距上次成功写入不足最小间隔</h2>
        <p>{gapBlock}</p>
        <p className="hint">定时触发遇到这种情况会直接跳过（不算失败）。这次是你手动点的，仍要执行就会照常写入，并在执行详情里注明越限。</p>
        <div className="modal-actions">
          <button type="button" className="btn btn-ghost" disabled={sending} onClick={() => setGapBlock(null)}>取消</button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={sending}
            onClick={() => { setGapBlock(null); void submitRun(true); }}
          >仍要执行</button>
        </div>
      </BaseDialog>}
    </div>
  );
}

function EditorSummary({
  schedule,
  enabled,
  cloud,
  timezone,
  quick,
  see,
  toggle,
}: {
  schedule: Schedule;
  enabled: boolean;
  cloud: boolean;
  timezone?: string;
  quick: boolean;
  see: boolean;
  toggle: () => void;
}) {
  const { next } = useSchedule(schedule, enabled, cloud, timezone);
  const label = !enabled ? "已暂停" : next ? "下次 " + next.day + " " + next.time : "请设置时间";
  return quick ? (
    <small className="ed-next">{label}</small>
  ) : (
    <button className="ed-strip" onClick={toggle}>
      {label}
      <span className="push" />
      {see ? "返回编辑" : "执行预览"}
      <ChevronRight size={14} />
    </button>
  );
}
