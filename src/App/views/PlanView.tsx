import { useMemo, useState } from "react";
import { CalendarClock, Cloud, KeyRound, Play, Plus, Trash2 } from "lucide-react";
import {
  type AppConfig,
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
import type { Notify } from "../useToast";
import TaskCreateModal from "./TaskCreateModal";

interface Props {
  active: boolean;
  tasks: AppConfig["tasks"];
  handoffs?: AppConfig["handoffs"];
  connections: SiteConnection[];
  status: Status | null;
  last: LastRun | null;
  running: boolean;
  runningTaskId?: string | null;
  accountCount: number;
  templates: SiteTemplate[];
  onTemplates: (list: SiteTemplate[]) => void;
  showAddTask: boolean;
  onOpenAddTask: () => void;
  onCloseAddTask: () => void;
  newCheckin: NewCheckin | null;
  onNewCheckin: (value: NewCheckin | null) => void;
  onAddTask: (kind: TaskKind, target?: string, binding?: DailyBinding) => Promise<string | undefined>;
  onConfirmManual: (id: string, day: string) => Promise<void>;
  onCreateCheckin: () => Promise<void>;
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
  onNotify: Notify;
  onRunRemote: (deviceId: number, taskId: string) => void;
}

/** 任务计划：新建任务弹窗、任务卡列表、以及「有授权但没任务在用」的站点账号 */
export default function PlanView({
  active,
  tasks,
  handoffs,
  connections,
  status,
  last,
  running,
  runningTaskId = null,
  accountCount,
  templates,
  onTemplates,
  showAddTask,
  onOpenAddTask,
  onCloseAddTask,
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
          <button className="btn btn-primary" aria-haspopup="dialog" onClick={onOpenAddTask}>
            <Plus size={16} aria-hidden="true" />
            新建任务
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

      <ScheduleOverview nextRun={status?.next_run ?? "计算中…"} last={last} tasks={admitted} />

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
              {tasks.length || remoteCloudTasks.length ? (
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setFilter("all")}>
                  显示全部任务
                </button>
              ) : (
                <button type="button" className="btn btn-primary btn-sm" aria-haspopup="dialog" onClick={onOpenAddTask}>
                  <Plus size={14} aria-hidden="true" />新建任务
                </button>
              )}
            </div>
          )}
          {localVisible.map((task) => (
            <TaskCard
              key={task.id}
              task={task}
              handingOff={handoffs?.[task.id]?.pending}
              status={statusOf.get(task.id)}
              running={running}
              runningTaskId={runningTaskId}
              accountCount={accountCount}
              connections={connections}
              templates={templates}
              binding={status?.binding != null}
              onChange={(patch) => onChangeTask(task.id, patch)}
              onCommit={onCommit}
              onChangeSchedule={(patch) => onChangeSchedule(task.id, patch)}
              onRun={() => onRun(task)}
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

      {showAddTask && (
        <TaskCreateModal
          tasks={tasks}
          templates={templates}
          onTemplates={onTemplates}
          newCheckin={newCheckin}
          onNewCheckin={onNewCheckin}
          onAddTask={onAddTask}
          onCreateCheckin={onCreateCheckin}
          onClose={onCloseAddTask}
          onNotify={onNotify}
          checkinForm={checkinForm}
        />
      )}
    </section>
  );
}
