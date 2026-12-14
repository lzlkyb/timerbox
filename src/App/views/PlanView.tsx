import { useMemo, useState } from "react";
import candidates from "../../../src-tauri/assets/sites/签到候选.json";
import { Bell, CalendarClock, Cloud, Footprints, KeyRound, Play, Plus, Trash2, X } from "lucide-react";
import {
  KIND_LABEL,
  type AppConfig,
  type DailySite,
  type DailyBinding,
  type LastRun,
  type Schedule,
  type SiteCheckinTask,
  type SiteConnection,
  type SiteTemplate,
  type Status,
  type TaskConfig,
  type TaskKind,
  type TaskPatch,
} from "../../api";
import { taskCanRun } from "../../checkin";
import ScheduleOverview from "../../ScheduleOverview";
import TaskCard from "../../TaskCard";
import type { CloudCtl } from "../useCloud";
import type { NewCheckin } from "../meta";
import CheckinForm from "./CheckinForm";

interface Props {
  active: boolean;
  tasks: AppConfig["tasks"];
  connections: SiteConnection[];
  status: Status | null;
  last: LastRun | null;
  now: Date;
  running: boolean;
  accountCount: number;
  templates: SiteTemplate[];
  onTemplates: (list: SiteTemplate[]) => void;
  showAddTask: boolean;
  onToggleAddTask: () => void;
  newCheckin: NewCheckin | null;
  onNewCheckin: (value: NewCheckin | null) => void;
  onAddTask: (kind: TaskKind, target?: string, binding?: DailyBinding) => Promise<string | undefined>;
  onConfirmManual: (id: string, day: string) => Promise<void>;
  onCreateCheckin: () => void;
  checkinForm: React.RefObject<HTMLFormElement | null>;
  onRunAll: () => void;
  onCancelBind: () => void;
  onChangeTask: (id: string, patch: TaskPatch) => void;
  onCommit: () => void;
  onChangeSchedule: (id: string, patch: Partial<Schedule>) => void;
  onRun: (task: TaskConfig) => void;
  onRemove: (task: TaskConfig) => void;
  onBind: (task: SiteCheckinTask, mode: "bind" | "reauth") => void;
  onUnbind: (task: SiteCheckinTask) => void;
  onSetCloud: (task: TaskConfig, enabled: boolean) => Promise<void>;
  cloud: CloudCtl;
  confirmRemove: string | null;
  confirmOrphan: string | null;
  onCreateTaskFor: (connection: SiteConnection) => void;
  onRemoveConnection: (connection: SiteConnection) => void;
  onNotify: (msg: string) => void;
  onRunRemote: (deviceId: number, taskId: string) => void;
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

/** 任务计划：新建任务、任务卡列表、以及「有授权但没任务在用」的站点账号 */
export default function PlanView({
  active,
  tasks,
  connections,
  status,
  last,
  now,
  running,
  accountCount,
  templates,
  onTemplates,
  showAddTask,
  onToggleAddTask,
  newCheckin,
  onNewCheckin,
  onAddTask,
  onConfirmManual,
  onCreateCheckin,
  checkinForm,
  onRunAll,
  onCancelBind,
  onChangeTask,
  onCommit,
  onChangeSchedule,
  onRun,
  onRemove,
  onBind,
  onUnbind,
  onSetCloud,
  cloud,
  confirmRemove,
  confirmOrphan,
  onCreateTaskFor,
  onRemoveConnection,
  onNotify,
  onRunRemote,
}: Props) {
  const [manualSite, setManualSite] = useState("");
  const [bindingDaily, setBindingDaily] = useState(false);
  const [dailySite, setDailySite] = useState<DailySite>("workbuddy");
  const [target, setTarget] = useState("");
  const accounts = tasks.filter((t) => (t.kind === "daily-checkin" || t.kind === "manual-checkin") && t.site === dailySite);
  const current = accounts.find((t) => t.id === target);
  const original = tasks.find((t) => t.kind === "manual-checkin" && t.site === manualSite);
  const upgradeId = manualSite === "seekai" ? "seekai.daily-checkin" : manualSite === "jianzhile" ? "jianzhile.assisted" : null;
  const upgrade = templates.find((t) => t.id === upgradeId);
  const selected = candidates.find((s) => s.id === manualSite);
  const [filter, setFilter] = useState<"all" | "local" | "cloud">("all");
  const statusOf = useMemo(() => {
    const m = new Map<string, Status["tasks"][number]>();
    for (const t of status?.tasks ?? []) m.set(t.task_id, t);
    return m;
  }, [status]);

  // 有授权、却没有任务在用：删过签到任务，或者主窗口在绑定期间被关掉、事件没人收。
  // 不摆出来的话，浏览器里那个还登录着的会话就没人记得、也没处解除。
  const orphans = connections.filter(
    (c) => !tasks.some((t) => t.kind === "site-checkin" && t.connection === c.id),
  );

  const admitted = tasks.filter((t) => t.kind !== "site-checkin" || t.cloud ||
    connections.some((c) => c.id === t.connection && c.auth_state === "ok" && (t.template === "jianzhile.assisted" || c.verification?.verified_day)));
  const scheduled = tasks.filter((t) => t.enabled && t.schedule.times.length > 0);
  // 「全部执行一次」要有至少一个此刻真能跑的任务：刷步看账号，签到看授权
  const anyRunnable = admitted.some(
    (t) => t.schedule.times.length > 0 && taskCanRun(t, accountCount, connections),
  );
  const runAllTitle =
    scheduled.length === 0
      ? "没有启用中的定时任务"
      : "没有可执行的任务：刷步需要启用的账号，签到需要先绑定账号并完成跨日验证";

  // 当前设备的云端快照已由本机任务卡呈现；仅把账号下其他设备的云端执行任务补进统一列表。
  const remoteCloudTasks = (cloud.dashboard?.tasks ?? []).filter(
    (task) => task.executor === "cloud" && task.device_id !== cloud.cloud?.device_id,
  );
  const localVisible = tasks.filter((task) => filter === "all" || (filter === "cloud" ? task.cloud : !task.cloud));
  const remoteVisible = filter === "local" ? [] : remoteCloudTasks;

  return (
    <section id="view-plan" hidden={!active} aria-labelledby="plan-heading">
      <div className="page-head">
        <h1 id="plan-heading">任务计划</h1>
        <div className="page-actions">
          {/* 「新建任务」是这一页真正的高频动作，主视觉给它；
              「全部执行一次」是低频批量操作，降为次级按钮。 */}
          <button className="btn btn-primary" aria-expanded={showAddTask} onClick={() => { setManualSite(""); onToggleAddTask(); }}>
            {showAddTask ? <X size={16} aria-hidden="true" /> : <Plus size={16} aria-hidden="true" />}
            {showAddTask ? "取消新建" : "新建任务"}
          </button>
          <button
            className="btn btn-ghost"
            onClick={onRunAll}
            disabled={running || !anyRunnable}
            title={anyRunnable ? undefined : runAllTitle}
          >
            {running ? <span className="spinner" aria-hidden="true" /> : <Play size={16} aria-hidden="true" />}
            {running ? "执行中…" : "全部执行一次"}
          </button>
        </div>
      </div>

      <ScheduleOverview now={now} nextRun={status?.next_run ?? "计算中…"} last={last} tasks={admitted} />

      <section className="list-section" aria-labelledby="tasks-heading">
        <div className="section-heading">
          <h2 id="tasks-heading">任务列表</h2>
          <div className="task-list-toolbar">
            <div className="task-filter" role="group" aria-label="按执行位置筛选">
              {([["all", "全部"], ["local", "本地"], ["cloud", "云端"]] as const).map(([value, label]) => (
                <button key={value} type="button" aria-pressed={filter === value} onClick={() => setFilter(value)}>{label}</button>
              ))}
            </div>
            <span>{localVisible.length + remoteVisible.length} 项任务</span>
          </div>
        </div>
        <div className="panel task-list">
          {/* 绑定进行中：用户此刻要做的是去那个浏览器窗口里登录 */}
          {status?.binding && (
            <div className="bind-banner" role="status">
              <KeyRound size={16} aria-hidden="true" />
              <div className="bind-banner-text">
                <strong>请在弹出的浏览器窗口里完成 {status.binding.site} 登录</strong>
                <span>
                  TimerBox 不接触你的站点密码；验证码和授权确认都由你在那个窗口里完成，最多等待 10 分钟。
                </span>
              </div>
              <button className="btn btn-ghost btn-sm" onClick={onCancelBind}>
                取消
              </button>
            </div>
          )}
          {showAddTask && !newCheckin?.task && (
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
                        else onAddTask(kind);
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
          {showAddTask && !newCheckin && manualSite === "daily-checkin" && (
            <div className="task-create-flow task-create-flow-step2">
              <div className="task-flow-head">
                <span className="task-flow-step">02</span>
                <div className="task-flow-copy">
                  <strong>后台自动签到 · 试用</strong>
                  <span>{current ? "更新授权或升级提醒会保留原时间和启用状态。" : "每个账号单独建任务。默认每天 09:00 本机执行，可在任务卡切换到云端。"}</span>
                </div>
                <button type="button" className="link-btn task-flow-back" onClick={() => setManualSite("")}>上一步</button>
              </div>
              <form className="task-kind-form checkin-form" onSubmit={async (event) => {
                event.preventDefault();
                if (bindingDaily || current?.cloud) return;
                const fields = new FormData(event.currentTarget);
                const token = String(fields.get("access") ?? "").trim();
                (event.currentTarget.elements.namedItem("access") as HTMLInputElement).value = "";
                if (!token) return;
                setBindingDaily(true);
                try {
                  if (await onAddTask("daily-checkin", undefined, { site: dailySite, alias: String(fields.get("alias") ?? ""), target: current?.id, token })) {
                    setTarget(""); setManualSite("");
                  }
                } finally { setBindingDaily(false); }
              }}>
                <label className="field"><span>签到平台</span>
                  <select value={dailySite} disabled={bindingDaily} onChange={(e) => { setDailySite(e.target.value as DailySite); setTarget(""); }}>
                    <option value="workbuddy">WorkBuddy</option><option value="xingchi">星驰 API</option>
                  </select>
                </label>
                <label className="field"><span>账号任务</span>
                  <select value={current?.id ?? ""} disabled={bindingDaily} onChange={(e) => setTarget(e.target.value)}>
                    <option value="">添加新账号</option>
                    {accounts.map((t) => <option key={t.id} value={t.id}>{t.name} · {t.kind === "manual-checkin" ? "升级提醒" : "更新授权"}</option>)}
                  </select>
                </label>
                {current?.cloud ? <p className="hint">请先将此账号切回本机，更新授权后再切回云端。</p> : <>
                  {current?.kind !== "daily-checkin" && <label className="field"><span>账号昵称</span>
                    <input key={dailySite + target} name="alias" placeholder="例如 主号" required maxLength={24} disabled={bindingDaily} />
                  </label>}
                  <label className="field"><span>{dailySite === "workbuddy" ? "WorkBuddy 访问令牌" : "星驰面板访问令牌"}</span>
                    <input key={dailySite + target} name="access" type="password" required autoComplete="off" maxLength={4096} disabled={bindingDaily} />
                  </label>
                  <p className="hint">仅使用本人获准用于签到的令牌。先只读验证，保存到系统凭据库。切换云端时才会上传，过期需重新授权。</p>
                  <button className="btn btn-primary" disabled={bindingDaily}>{bindingDaily ? "正在验证…" : current?.kind === "manual-checkin" ? "验证并升级提醒" : current ? "验证并更新授权" : "验证并创建任务"}</button>
                </>}
              </form>
            </div>
          )}
          {showAddTask && !newCheckin && selected && (
            <div className="task-create-flow task-create-flow-step2">
              <div className="task-flow-head">
                <span className="task-flow-step">02</span>
                <div className="task-flow-copy"><strong>选择签到提醒</strong>
                  <span>每天 09:00 本机提醒，可调整时间。需自行签到并确认，暂不自动领取。</span>
                </div>
                <button type="button" className="link-btn task-flow-back" onClick={() => setManualSite("")}>上一步</button>
              </div>
              <div className="task-kind-form checkin-form">
                <label className="field"><span>提醒目标</span>
                  <select value={manualSite} onChange={(event) => setManualSite(event.target.value)}>
                    {candidates.map((s) => <option key={s.id} value={s.id}>{s.label}</option>)}
                  </select>
                </label>
                <p className="hint">{selected.origin} · {selected.note}</p>
                {original && upgrade ? (
                  <button type="button" className="btn btn-primary" onClick={() => {
                    setManualSite("");
                    onNewCheckin({ template: upgrade.id, method: upgrade.methods[0].id, task: original.id });
                  }}>绑定账号并升级原提醒</button>
                ) : <button type="button" className="btn btn-primary" onClick={() => onAddTask("manual-checkin", selected.id)}>创建提醒</button>}
              </div>
            </div>
          )}
          {showAddTask && newCheckin && (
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
                onSubmit={onCreateCheckin}
                notify={onNotify}
              />
            </div>
          )}
          {localVisible.length + remoteVisible.length > 0 && (
            <div className="task-column-head" aria-hidden="true">
              <span>任务</span><span>定时</span><span>操作</span>
            </div>
          )}
          {localVisible.length + remoteVisible.length === 0 && !showAddTask && (
            <div className="empty">
              <CalendarClock size={24} aria-hidden="true" />
              <strong>{tasks.length || remoteCloudTasks.length ? "没有符合筛选条件的任务" : "还没有任务"}</strong>
              <span>{tasks.length || remoteCloudTasks.length ? "切换执行位置筛选，查看其他任务。" : "新建任务后，可以为它设置执行时间。"}</span>
            </div>
          )}
          {localVisible.map((task) => (
            <TaskCard
              key={task.id}
              task={task}
              status={statusOf.get(task.id)}
              running={running}
              accountCount={accountCount}
              connections={connections}
              templates={templates}
              binding={status?.binding != null}
              onChange={(patch) => onChangeTask(task.id, patch)}
              onCommit={onCommit}
              onChangeSchedule={(patch) => onChangeSchedule(task.id, patch)}
              onRun={() => onRun(task)}
              now={now}
              onConfirmManual={onConfirmManual}
              onRemove={() => onRemove(task)}
              onBind={onBind}
              onUnbind={onUnbind}
              onSetCloud={(item, enabled) => {
                // 切换后原来的筛选条件会隐藏这张卡，也会丢掉清理失败的提示。
                setFilter("all");
                return onSetCloud(item, enabled);
              }}
              cloud={cloud}
              removeArmed={confirmRemove === task.id}
              onNotify={onNotify}
            />
          ))}
          {remoteVisible.map((task) => (
            <div className="task remote-task" key={String(task.device_id) + ":" + task.local_id}>
              <div className="task-head">
                <div className="task-identity">
                  <div className="task-main">
                    <strong className="remote-task-name">{task.name}</strong>
                    <div className="task-tags">
                      <span className="tag">{task.kind === "zepp-step" ? "刷步" : task.kind === "site-checkin" ? "站点签到" : task.kind}</span>
                      <span className="tag tag-cloud"><Cloud size={11} aria-hidden="true" />云端</span>
                      <span className="tag">{task.enabled ? "已启用" : "已暂停"}</span>
                    </div>
                  </div>
                </div>
                <div className="task-meta"><span className="task-times">{task.schedule?.times?.join(" / ") || "未设置执行时间"}</span><span className="muted">{task.device_name ?? "其他设备"}</span></div>
                <div className="task-actions">
                  <button className="btn btn-ghost btn-sm" onClick={() => task.device_id != null && onRunRemote(task.device_id, task.local_id)} disabled={!task.enabled || task.device_id == null}> <Play size={14} aria-hidden="true" />执行</button>
                </div>
              </div>
            </div>
          ))}

          {orphans.length > 0 && (
            <div className="orphan-list" aria-labelledby="orphan-heading">
              <div className="orphan-head" id="orphan-heading">
                已授权、但没有任务在用的站点账号
              </div>
              {orphans.map((connection) => {
                const site =
                  templates.find((t) => t.id === connection.template)?.label ??
                  connection.template;
                return (
                  <div className="orphan" key={connection.id}>
                    <KeyRound size={16} aria-hidden="true" />
                    {connection.auth_state !== "ok" && <span className="tag tag-warn">需重新授权</span>}
                    <span className="orphan-name">
                      {site} · {connection.account_label}
                    </span>
                    <button
                      className="btn btn-ghost btn-sm"
                      onClick={() => onCreateTaskFor(connection)}
                    >
                      创建签到任务
                    </button>
                    {confirmOrphan === connection.id ? (
                      <button
                        className="btn btn-danger btn-sm"
                        title="确认解除授权"
                        onClick={() => onRemoveConnection(connection)}
                      >
                        确认解除授权
                      </button>
                    ) : (
                      <button
                        className="icon-btn icon-danger"
                        title="解除授权"
                        aria-label={`解除 ${site} ${connection.account_label} 的授权`}
                        onClick={() => onRemoveConnection(connection)}
                      >
                        <Trash2 size={16} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                );
              })}
              <p className="hint">
                浏览器里这些账号还保持着登录。不再用了就解除授权：会连同登录会话一起清掉。
              </p>
            </div>
          )}
        </div>
      </section>
    </section>
  );
}
