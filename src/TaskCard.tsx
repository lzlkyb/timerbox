import { useState } from "react";
import { ChevronDown, KeyRound, Play, Trash2 } from "lucide-react";
import TimePicker from "./TimePicker";
import ZeppFields from "./TaskCard/ZeppFields";
import IntervalFill from "./TaskCard/IntervalFill";
import {
  KIND_LABEL,
  type CloudCred,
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

const WEEK_LABELS = ["日", "一", "二", "三", "四", "五", "六"];

/** 「由云端执行」下面那行说明：开启之前先讲清楚这意味着什么 */
const CLOUD_HINT =
  "电脑关机时由云端按计划代为执行；开启会把该站点的登录会话加密上传到你的云端服务器（Zepp 则是账号密码），可随时关闭并删除。";

/** 输入框读数：清空或非法时保留原值，避免存入 NaN / 0 */

interface Props {
  task: TaskConfig;
  status?: TaskStatus;
  running: boolean;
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
  onRemove: () => void;
  /** 签到任务：绑定账号，或给已有授权重新登录 */
  onBind?: (task: SiteCheckinTask, mode: "bind" | "reauth") => void;
  onUnbind?: (task: SiteCheckinTask) => void;
  /**
   * 开关「由云端执行」。开启时后端要先上传凭据（站点签到会开一次无头浏览器读登录会话），
   * 要等几秒；没成时带着后端给的原因 reject，原因留在这张卡片上。
   */
  onSetCloud?: (task: TaskConfig, enabled: boolean) => Promise<void>;
  /**
   * 这个任务在云端那边拿着谁的账号。开着「由云端执行」时显示给用户看，
   * 与本地当前账号不一致就说明云端那份是旧的。
   */
  cloudCred?: CloudCred;
  /** 重新上传凭据：上次没传上去时的补救，不必把开关关掉再开一次 */
  onRetryCloud?: () => void;
  /** 删除已进入待确认态：按钮要显式变成「确认删除」，否则用户会重复误点 */
  removeArmed?: boolean;
  onNotify: (msg: string) => void;
}

export default function TaskCard({
  task,
  status,
  running,
  accountCount,
  connections = [],
  templates = [],
  binding = false,
  onChange,
  onCommit,
  onChangeSchedule,
  onRun,
  onRemove,
  onBind,
  onUnbind,
  onSetCloud,
  cloudCred,
  onRetryCloud,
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
  const spec = specOf(task);

  const checkin = task.kind === "site-checkin" ? task : null;
  const auth = checkin ? checkinAuth(checkin, connections) : null;
  const site = checkin ? templates.find((t) => t.id === checkin.template) : undefined;
  const siteLabel = site?.label ?? checkin?.template ?? "";
  const bound = auth && auth.state !== "unbound" ? auth.connection : null;
  const methodLabel = bound
    ? (site?.methods.find((m) => m.id === bound.login_method)?.label ?? bound.login_method)
    : "";
  // 刷步看有没有启用的 Zepp 账号，签到看站点授权是否可用
  const canRun = taskCanRun(task, accountCount, connections);
  const blockReason = runBlockReason(task, accountCount, connections);
  const needsAuth = auth !== null && auth.state !== "bound";
  const cloudOn = task.cloud;
  const cloudReason = cloudBlockReason(task, accountCount, templates);
  // 不满足条件的任务不提供开关，只把原因淡淡地写在那里；
  // 已经开着的一律留开关 —— 总得关得掉
  const cloudOffered = cloudOn || cloudReason === null;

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
      onNotify("至少要选一天，否则不会自动执行");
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
              onChange={(e) => onChange({ name: e.target.value })}
              onBlur={onCommit}
              aria-label="任务名称"
              title="任务名，可改"
            />
            <div className="task-tags">
              <span className="tag">{KIND_LABEL[task.kind]}</span>
              {auth &&
                (auth.state === "bound" ? (
                  <span className="tag">{siteLabel} · {auth.connection.account_label}</span>
                ) : (
                  <span className="tag tag-warn">
                    {auth.state === "reauth" ? "需重新授权" : "待授权"}
                  </span>
                ))}
              {cloudOn && <span className="tag">云端执行</span>}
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
          {task.enabled && timeText && status && (
            <span className="task-next">下次 {status.next_run}</span>
          )}
        </div>
        <div className="task-actions">
          {/* 授权不可用时，「执行」的位置换成绑定/重新授权：这是这张卡片
              此刻唯一有意义的动作，点执行只会再撞一次登录页 */}
          {checkin && needsAuth ? (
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
              onClick={onRun}
              disabled={running || !canRun}
              title={blockReason ?? "立即执行这个任务"}
            >
              <Play size={14} aria-hidden="true" />执行
            </button>
          )}
          <button
            className="icon-btn expand-task"
            title={open ? "收起设置" : "展开设置"}
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
          >
            <ChevronDown size={18} aria-hidden="true" />
          </button>
          {removeArmed ? (
            <button
              className="btn btn-danger btn-sm"
              title="确认删除任务"
              onClick={onRemove}
            >
              确认删除
            </button>
          ) : (
            <button className="icon-btn icon-danger" title="删除任务" onClick={onRemove}>
              <Trash2 size={16} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>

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

          {cloudOffered ? (
            <div className="field">
              <span>执行位置</span>
              <div className="toggle-row">
                <label className="switch">
                  <input
                    type="checkbox"
                    role="switch"
                    aria-label="由云端执行"
                    aria-describedby={`cloud-hint-${task.id}`}
                    checked={cloudOn}
                    disabled={cloudBusy !== null}
                    onChange={(e) => void setCloud(e.target.checked)}
                  />
                  <span className="track" />
                </label>
                <span className="muted" aria-live="polite">
                  {cloudBusy === null ? (
                    cloudOn ? "云端执行" : "这台电脑"
                  ) : (
                    <>
                      <span className="spinner" aria-hidden="true" />
                      {cloudBusy === "on"
                        ? checkin
                          ? "正在读取站点登录会话并上传…"
                          : "正在上传账号信息…"
                        : "正在关闭…"}
                    </>
                  )}
                </span>
              </div>
              <p className="hint" id={`cloud-hint-${task.id}`}>
                {CLOUD_HINT}
              </p>
              {/* 云端手里拿的是哪个账号：本地换了账号而云端还是旧的时候，用户
                  只会在第二天收到一条「登录失败」。这里先说出来，并给一键补救 */}
              {cloudOn && cloudCred?.label ? (
                <p className="hint task-cloud-cred">
                  云端使用：{cloudCred.label}
                  {cloudCred.current && cloudCred.current !== cloudCred.label ? (
                    <>
                      {" · "}本地已换成 {cloudCred.current}，
                      <button
                        type="button"
                        className="btn btn-ghost btn-sm"
                        onClick={onRetryCloud}
                        disabled={cloudBusy !== null}
                      >
                        重新上传
                      </button>
                    </>
                  ) : null}
                </p>
              ) : null}
              {/* 已经开着、可条件已经不满足：多半是别处的修改绕过了检查。说出来，别让它悄悄不跑 */}
              {cloudOn && cloudReason && (
                <p className="hint task-cloud-error" role="alert">
                  云端执行的条件已不满足：{cloudReason}
                </p>
              )}
              {cloudError && (
                <p className="hint task-cloud-error" role="alert">
                  {cloudError}
                </p>
              )}
            </div>
          ) : (
            <p className="hint">{cloudReason}</p>
          )}

          {checkin && (
            <div className="field">
              <span>站点账号</span>
              {auth?.state === "bound" ? (
                <div className="field-row">
                  <span>
                    {siteLabel} · {auth.connection.account_label}
                  </span>
                  <span className="muted">通过 {methodLabel} 登录</span>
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
    </div>
  );
}
