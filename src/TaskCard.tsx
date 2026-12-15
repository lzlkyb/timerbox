import { openUrl } from "@tauri-apps/plugin-opener";
import candidates from "../src-tauri/assets/sites/签到候选.json";
import { useState } from "react";
import { ChevronDown, Cloud, KeyRound, Monitor, Play, Trash2 } from "lucide-react";
import TimePicker from "./TimePicker";
import CloudField from "./TaskCard/CloudField";
import ZeppFields from "./TaskCard/ZeppFields";
import IntervalFill from "./TaskCard/IntervalFill";
import LocationDialog, { type LocationAction } from "./TaskCard/LocationDialog";
import type { CloudCtl } from "./App/useCloud";
import {
  api,
  KIND_LABEL,
  type Schedule,
  type SiteCheckinTask,
  type SiteConnection,
  type SiteTemplate,
  type TaskConfig,
  type TaskPatch,
  type TaskStatus,
  specOf,
} from "./api";
import { cloudBlockReason, checkinAuth, runBlockReason, taskCanRun } from "./checkin";
import { useTwoStep } from "./useTwoStep";
import { useLocalDay } from "./useNow";
import type { Notify } from "./App/useToast";

const WEEK_LABELS = ["日", "一", "二", "三", "四", "五", "六"];

/** 输入框读数：清空或非法时保留原值，避免存入 NaN / 0 */

interface Props {
  task: TaskConfig;
  status?: TaskStatus;
  running: boolean;
  /** 正在执行的任务 id：只有这一张卡显示转圈，其余禁用并说明原因 */
  runningTaskId?: string | null;
  accountCount: number;
  /** 站点授权与模板：签到任务据此显示绑定状态 */
  connections?: SiteConnection[];
  templates?: SiteTemplate[];
  /** 有账号绑定正在进行。同一时刻只允许一个，其余的绑定按钮先停下 */
  binding?: boolean;
  onChange: (patch: TaskPatch) => void;
  onCommit: () => void;
  onChangeSchedule: (patch: Partial<Schedule>) => void;
  onRun: () => void;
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
  handingOff?: boolean;
  /** 删除已进入待确认态：按钮要显式变成「确认删除」，否则用户会重复误点 */
  removeArmed?: boolean;
  onNotify: Notify;
}

export default function TaskCard({
  task,
  status,
  running,
  runningTaskId = null,
  accountCount,
  connections = [],
  templates = [],
  binding = false,
  onChange,
  onCommit,
  onChangeSchedule,
  onRun,
  onConfirmManual,
  onRemove,
  onBind,
  onUnbind,
  onSetCloud,
  cloud,
  handingOff = false,
  removeArmed = false,
  onNotify,
}: Props) {
  const [open, setOpen] = useState(false);
  const [intervalHours, setIntervalHours] = useState(4);
  /** 解除授权的两段式确认：解绑会连同浏览器里的登录会话一起删掉 */
  const [unbindArmed, tapUnbind] = useTwoStep<string>();
  /** 「由云端执行」正在处理：开关先停住，免得连点两次、上传两遍 */
  const [cloudBusy, setCloudBusy] = useState<"on" | "off" | null>(null);
  /** 上一次开关没成时后端给的原因。留在卡片上，不像 toast 那样一闪而过 */
  const [cloudError, setCloudError] = useState<string | null>(null);
  const [locationAction, setLocationAction] = useState<LocationAction | null>(null);
  const spec = specOf(task);
  const manual = task.kind === "manual-checkin" ? task : null;
  const target = manual && candidates.find((s) => s.id === manual.site);
  const day = useLocalDay();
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

  async function assistCheckin() {
    setPreviewing(true);
    try {
      onNotify(await api.assistCheckin(task.id));
      // 重新走只读执行流程，把站点确认结果写进本账号的运行记录。
      onRun();
    } catch (e) {
      onNotify("签到待核实。" + String(e), "error");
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
  // 刷步看有没有启用的 Zepp 账号，签到看站点授权是否可用
  const canRun = task.cloud ? task.enabled : taskCanRun(task, accountCount, connections);
  const blockReason = task.cloud
    ? task.enabled ? null : "任务已暂停"
    : runBlockReason(task, accountCount, connections);
  const needsAuth = auth !== null && auth.state !== "bound";
  const cloudOn = task.cloud;
  const assisted = checkin?.template === "jianzhile.assisted";
  const pending = !assisted && !cloudOn && auth?.state === "bound" && !bound?.verification?.verified_day;
  const progress = bound?.verification?.first_day
    ? "已验证 1 天 · 重启 TimerBox 后请在另一天再执行一次"
    : "待验证 · 请先单独执行，跨日并重启验证后开始定时";
  const cloudReason = cloudBlockReason(task, accountCount, templates) ??
    (!cloudOn && needsAuth ? "请先绑定有效的站点账号，再切换到云端" : pending ? "请先在本机完成两个签到日和重启验证" : null);
  // 不满足条件的任务不提供开关，只把原因淡淡地写在那里；
  // 已经开着的一律留开关 —— 总得关得掉
  const cloudOffered = cloudOn || cloudReason === null;

  const waiting = Boolean(cloud && !cloud.cloud);
  const switching = cloudBusy !== null;
  const locked = handingOff || switching || waiting || cloud?.busy || !onSetCloud;
  const uploadHint = task.kind === "daily-checkin" ? "加密上传该账号的访问令牌" : checkin ? "加密上传站点登录会话" : "加密上传 Zepp 账号和密码";

  /** 开关「由云端执行」。后端给的原因原样留在卡片上：toast 一闪而过，来不及读 */
  async function setCloud(enabled: boolean) {
    if (!onSetCloud || cloudBusy !== null) return;
    setCloudError(null);
    setCloudBusy(enabled ? "on" : "off");
    try {
      await onSetCloud(task, enabled);
    } catch (e) {
      setCloudError(typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
    } finally {
      setCloudBusy(null);
    }
  }

  function requestLocation(enabled: boolean) {
    if (locked || enabled === cloudOn || !cloudOffered) return;
    if (!enabled) setLocationAction("local");
    else if (cloud && !cloud.cloud?.paired) setLocationAction("enable");
    else void setCloud(true);
  }

  function run() {
    if (task.cloud && cloud && !cloud.cloud?.paired) setLocationAction("run");
    else onRun();
  }

  /** 时间点由 TimePicker 直接给出合法值，这里只负责落库，不再做字符串解析 */
  function setTimes(times: string[]) {
    onChangeSchedule({ times });
    onCommit();
  }

  function toggleWeekday(d: number) {
    const has = task.schedule.weekdays.includes(d);
    const next = has
      ? task.schedule.weekdays.filter((x) => x !== d)
      : [...task.schedule.weekdays, d].sort((a, b) => a - b);
    // 一天都不选等于永不执行，前端先拦一次给出明确提示（后端还会兜底成每天）
    if (next.length === 0) {
      onNotify("至少要选一天，否则不会自动执行", "error");
      return;
    }
    onChangeSchedule({ weekdays: next });
    onCommit();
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

  const weekdayText =
    task.schedule.weekdays.length === 7
      ? "每天"
      : task.schedule.weekdays.map((d) => `周${WEEK_LABELS[d]}`).join("、");
  const jitterText = task.schedule.jitter_mins > 0 ? `+0~${task.schedule.jitter_mins} 分` : "准点";
  const timeText = task.schedule.times.join(" / ");
  const isRunning = running && runningTaskId === task.id;

  return (
    <div className="task">
      <div className="task-head">
        <div className="task-identity">
          <label className="switch">
            <input
              type="checkbox"
              role="switch"
              aria-label={`启用任务 ${task.name}`}
              checked={task.enabled}
              disabled={switching}
              onChange={(e) => {
                onChange({ enabled: e.target.checked });
                onCommit();
              }}
            />
            <span className="track" />
          </label>
          <div className="task-main">
            <input
              className="task-name"
              value={task.name}
              readOnly={switching}
              onChange={(e) => onChange({ name: e.target.value })}
              onBlur={onCommit}
              aria-label="任务名称"
              title="任务名，可改"
            />
            <div className="task-tags">
              <span className="tag">{KIND_LABEL[task.kind]}</span>
              {target && <span className="tag">{target.label} · {confirmed ? "今日已手动确认" : "待手动签到"}</span>}
              {bound?.verification?.verified_day && !needsAuth && (
                <span className="tag" title={"验证日期 " + bound.verification.first_day + "、" + bound.verification.verified_day}>本机已验证</span>
              )}
              {auth &&
                (auth.state === "bound" ? (
                  <span className="tag">{siteLabel} · {auth.connection.account_label}</span>
                ) : (
                  <span className="tag tag-warn">
                    {auth.state === "reauth" ? "需重新授权" : "待授权"}
                  </span>
                ))}
              <div className="task-location" role="group" aria-label={task.name + "的执行位置"}>
                <button type="button" aria-pressed={!cloudOn} disabled={locked || !cloudOn}
                  title={cloudOn ? "切回本地执行" : "由这台电脑执行"} onClick={() => requestLocation(false)}>
                  <Monitor size={12} aria-hidden="true" />本地
                </button>
                <button type="button" aria-pressed={cloudOn} disabled={locked || cloudOn || !cloudOffered}
                  title={cloudOn ? "由云端执行" : cloudReason ?? "切换到云端，将" + uploadHint}
                  onClick={() => requestLocation(true)}>
                  <Cloud size={12} aria-hidden="true" />云端
                </button>
              </div>
              {task.enabled ? (
                status?.has_retry && <span className="tag tag-warn">待重试</span>
              ) : (
                <span className="task-paused">已暂停</span>
              )}
            </div>
          </div>
        </div>
        <div className="task-meta">
          <span className={timeText ? "task-times" : "muted"} title={timeText || undefined}>
            {timeText || "未设置执行时间"}
          </span>
          {timeText && <span className="muted">{weekdayText} · {jitterText}</span>}
          {assisted && <span className="task-next">本机定时核对 · 需本人签到</span>}
          {pending && <span className="task-next">{progress}</span>}
          {!pending && task.enabled && timeText && status && (
            <span className="task-next">下次 {status.next_run}</span>
          )}
        </div>
        <div className="task-actions">
          {/* 授权不可用时，「执行」的位置换成绑定/重新授权：这是这张卡片
              此刻唯一有意义的动作，点执行只会再撞一次登录页 */}
          {manual ? (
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
              onClick={assisted ? assistCheckin : run}
              disabled={handingOff || running || previewing || !canRun || switching || (task.cloud && waiting)}
              title={
                isRunning
                  ? "正在执行这个任务"
                  : running
                    ? "有任务正在执行，请稍候"
                    : blockReason ?? (assisted ? "在浏览器里完成签到，最多等待 3 分钟" : "立即执行这个任务")
              }
            >
              {isRunning ? (
                <span className="spinner" aria-hidden="true" />
              ) : (
                <Play size={14} aria-hidden="true" />
              )}
              {assisted ? (previewing ? "正在核对…" : "去签到并核对") : isRunning ? "执行中…" : "执行"}
            </button>
          )}
          <button
            className="icon-btn expand-task"
            title={open ? "收起设置" : "展开设置"}
            aria-label={open ? "收起设置" : "展开设置"}
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
          >
            <ChevronDown size={18} aria-hidden="true" />
          </button>
          {removeArmed ? (
            <button
              className="btn btn-danger btn-sm"
              title="确认删除任务"
              aria-label="确认删除任务"
              disabled={switching} onClick={onRemove}
            >
              确认删除
            </button>
          ) : (
            <button
              className="icon-btn icon-danger"
              title="删除任务"
              aria-label="删除任务"
              disabled={switching}
              onClick={onRemove}
            >
              <Trash2 size={16} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>

      {!open && switching && (
        <p className="hint location-feedback" role="status"><span className="spinner" aria-hidden="true" />
          {cloudBusy === "on" ? "正在" + uploadHint + "…" : "正在切回本地…"}
        </p>
      )}
      {handingOff && <p className="hint location-feedback" role="status">执行位置等待同步，确认前本机暂停执行</p>}
      {!handingOff && cloudError && !cloudError.includes("等待同步") && <p className="hint location-feedback task-cloud-error" role="alert">{cloudError}</p>}
      {open && (
        <div className="task-body">
          <div className="field">
            <span>执行时间</span>
            <TimePicker
              times={task.schedule.times}
              onChange={setTimes}
              onNotify={onNotify}
            />
          </div>

          <div className="field">
            <span>生效星期</span>
            <div className="week-row">
              {WEEK_LABELS.map((label, d) => (
                <button
                  key={d}
                  className="week-pill"
                  aria-pressed={task.schedule.weekdays.includes(d)}
                  onClick={() => toggleWeekday(d)}
                  title={`周${label}`}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          {task.kind === "daily-checkin" && (
            <p className="hint">后台查询今日状态，未签才领取。云端按北京时间执行。授权过期时，先切回本机，再从新建任务更新该账号的授权。</p>
          )}
          {manual && (
            <div className="field">
              <span>人工确认</span>
              <div className="field-row">
                <button type="button" className="btn btn-ghost btn-sm" onClick={onRun} disabled={!canRun || running || confirmed}>测试提醒</button>
                <button type="button" className="btn btn-primary btn-sm" onClick={() => void confirmToday()}
                  disabled={!canRun || !target || confirming || confirmed || !onConfirmManual}>
                  {confirmed ? "今日已手动确认" : "我已完成今日签到"}
                </button>
              </div>
              <p className="hint">{target?.note} 确认只记录本机日期，不核验到账。{manual.confirmed_day && " 上次确认 " + manual.confirmed_day}</p>
            </div>
          )}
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

          {checkin && (
            <div className="field">
              <span>站点账号</span>
              {auth?.state === "bound" ? (
                <div className="field-row">
                  <span>
                    {siteLabel} · {auth.connection.account_label}
                  </span>
                  <span className="muted">通过 {methodLabel} 登录</span>
                  {!task.cloud && site && "Click" in site.action && (
                    <button type="button" className="btn btn-ghost btn-sm" onClick={() => void preview()}
                      disabled={running || binding || previewing} title="仅查询当前账号，不提交签到，不计入验收">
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
                <span className="muted">还没有可用的站点授权</span>
              )}
            </div>
          )}

          <IntervalFill
            hours={intervalHours}
            onHours={setIntervalHours}
            onFill={fillInterval}
          />

          {spec.kind === "zepp-step" && (
            <ZeppFields
              spec={spec}
              schedule={task.schedule}
              onChange={onChange}
              onChangeSchedule={onChangeSchedule}
              onCommit={onCommit}
            />
          )}

          {checkin && (
            <p className="hint">
              签到在后台浏览器里完成，沿用你绑定时登录的站点会话。遇到验证码、授权过期或账号不一致时，
              任务会暂停并提醒你重新授权；结果不明的那次不会重复提交。
            </p>
          )}
        </div>
      )}

      {locationAction && (
        <LocationDialog
          action={locationAction}
          task={task}
          cloud={cloud}
          onCancel={() => setLocationAction(null)}
          onContinue={() => {
            setLocationAction(null);
            if (locationAction === "run") onRun();
            else void setCloud(locationAction === "enable");
          }}
        />
      )}
    </div>
  );
}
