import { useMemo } from "react";
import { CalendarClock, Footprints, KeyRound, Play, Plus, Trash2, X } from "lucide-react";
import {
  KIND_LABEL,
  type AppConfig,
  type CloudCred,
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
  onAddTask: (kind: TaskKind) => void;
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
  /** 每个「由云端执行」的任务在云端那边拿着谁的账号（见 `TaskCard` 的 `cloudCred`） */
  cloudCreds: CloudCred[];
  /** 重新上传凭据：上次没传上去时的补救 */
  onRetryCloud: () => void;
  confirmRemove: string | null;
  confirmOrphan: string | null;
  onCreateTaskFor: (connection: SiteConnection) => void;
  onRemoveConnection: (connection: SiteConnection) => void;
  onNotify: (msg: string) => void;
}

/** 模板健康度提示：只有 `pending` 以上才说话，已验证的站点不需要解释 */
function statusHint(t: SiteTemplate): string | null {
  switch (t.status) {
    case "broken":
      return `「${t.label}」的签到模板已失效，相关任务会被暂停，等模板更新。`;
    case "stale":
      return `「${t.label}」有一段时间没有成功记录，站点可能已经改版。`;
    case "pending":
      return `「${t.label}」的签到方式还没有在本机实测过：建议先「签到一次」跑通，再启用定时。`;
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
  cloudCreds,
  onRetryCloud,
  confirmRemove,
  confirmOrphan,
  onCreateTaskFor,
  onRemoveConnection,
  onNotify,
}: Props) {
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

  const scheduled = tasks.filter((t) => t.enabled && t.schedule.times.length > 0);
  // 「全部执行一次」要有至少一个此刻真能跑的任务：刷步看账号，签到看授权
  const anyRunnable = tasks.some(
    (t) => t.schedule.times.length > 0 && taskCanRun(t, accountCount, connections),
  );
  const runAllTitle =
    scheduled.length === 0
      ? "没有启用中的定时任务"
      : "没有可执行的任务：刷步需要启用的账号，签到需要先绑定站点账号";

  return (
    <section id="view-plan" hidden={!active} aria-labelledby="plan-heading">
      <div className="page-head">
        <h1 id="plan-heading">任务计划</h1>
        <div className="page-actions">
          {/* 「新建任务」是这一页真正的高频动作，主视觉给它；
              「全部执行一次」是低频批量操作，降为次级按钮。 */}
          <button className="btn btn-primary" aria-expanded={showAddTask} onClick={onToggleAddTask}>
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

      <ScheduleOverview now={now} nextRun={status?.next_run ?? "计算中…"} last={last} tasks={tasks} />

      <section className="list-section" aria-labelledby="tasks-heading">
        <div className="section-heading">
          <h2 id="tasks-heading">任务列表</h2>
          <span>{tasks.length} 项任务</span>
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
                  const Icon = kind === "site-checkin" ? KeyRound : Footprints;
                  const description = kind === "site-checkin"
                    ? "连接站点账号，按计划自动签到"
                    : "使用已启用的 Zepp Life 账号同步步数";
                  return (
                    <button
                      key={kind}
                      type="button"
                      className="task-kind-choice"
                      aria-label={
                        KIND_LABEL[kind] + "，" + description + "，" +
                        (kind === "site-checkin" ? "继续" : "创建")
                      }
                      data-description={description}
                      data-action={kind === "site-checkin" ? "继续" : "创建"}
                      aria-pressed={kind === "site-checkin" ? newCheckin !== null : undefined}
                      onClick={() => onAddTask(kind)}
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
          {tasks.length > 0 && (
            <div className="task-column-head" aria-hidden="true">
              <span>任务</span><span>定时</span><span>操作</span>
            </div>
          )}
          {tasks.length === 0 && !showAddTask && (
            <div className="empty">
              <CalendarClock size={24} aria-hidden="true" />
              <strong>还没有任务</strong>
              <span>新建任务后，可以为它设置执行时间。</span>
            </div>
          )}
          {tasks.map((task) => (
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
              onRemove={() => onRemove(task)}
              onBind={onBind}
              onUnbind={onUnbind}
              onSetCloud={onSetCloud}
              cloudCred={cloudCreds.find((c) => c.task_id === task.id)}
              onRetryCloud={onRetryCloud}
              removeArmed={confirmRemove === task.id}
              onNotify={onNotify}
            />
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
