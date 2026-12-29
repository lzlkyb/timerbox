import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import "./compactPlan.css";
import { Bell, Footprints, Sparkles, Cloud, X, ChevronUp, CalendarClock, History, Search, KeyRound, Play, Plus, Trash2 } from "lucide-react";
import PlanFrame, { highlightTask } from "./PlanFrame";
import {
  type Account,
  type AppConfig,
  type DailyBinding,
  type LastRun,
  type RunRecord,
  type Schedule,
  type SiteCheckinTask,
  type SiteConnection,
  type SiteTemplate,
  type Status,
  type TaskConfig,
  type TaskKind,
} from "../../api";
import { taskCanRun, checkinAuth, siteVerification, zeppAccountLabel, zeppAccountState, zeppResultAccount } from "../../checkin";
import ScheduleOverview from "../../ScheduleOverview";
import Replay, { replayName } from "../../Replay";
import { usePlanReplay } from "../usePlanReplay";
import { latestRuns, runSummary } from "../../执行明细";
import TaskCard from "../../TaskCard";
import type { CloudCtl } from "../useCloud";
import type { NewCheckin } from "../meta";
import type { Notify } from "../useToast";
import { useLocalDay } from "../../useNow";
import { snapshots, cloudProgress, taskKey, taskResult } from "../../planState";
import BatchPreview from "../../TaskCard/BatchPreview";
import RemoteTask from "../../TaskCard/RemoteTask";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";
import TaskCreateModal, { type TaskCreatePlan, type TaskCreatePreset } from "./TaskCreateModal";

const filters = [["all", "全部"], ["local", "本地"], ["cloud", "云端"], ["attention", "待处理"], ["paused", "已暂停"]] as const;
type Filter = typeof filters[number][0];

interface Props {
  focusTask: { id?: string; cloud?: boolean; attention?: boolean } | null;
  accounts: Account[];
  active: boolean;
  tasks: AppConfig["tasks"];
  handoffs?: AppConfig["handoffs"];
  connections: SiteConnection[];
  status: Status | null;
  last: LastRun | null;
  sky?: string;
  logs: RunRecord[];
  onOpenLogs: () => void;
  onViewLog: (id: string) => void;
  running: boolean;
  runningTaskId?: string | null;
  templates: SiteTemplate[];
  onTemplates: (list: SiteTemplate[]) => void;
  showAddTask: boolean;
  onOpenCloud?: () => void;
  onOpenAddTask: (preset?: TaskCreatePreset) => void;
  onFinishCloud: (ids: string[]) => Promise<void>;
  onCloseAddTask: () => void;
  newCheckin: NewCheckin | null;
  onNewCheckin: (value: NewCheckin | null) => void;
  onAddTask: (kind: TaskKind, target?: string, binding?: DailyBinding, plan?: TaskCreatePlan) => Promise<string | undefined>;
  /** 重新拉一遍配置：登录流程在弹窗内部直接落盘，父组件需要显式刷新 */
  onReload: () => Promise<void>;
  onConfirmManual: (id: string, day: string) => Promise<void>;
  onCreateCheckin: (plan?: TaskCreatePlan) => Promise<void>;
  checkinForm: React.RefObject<HTMLFormElement | null>;
  taskPreset?: TaskCreatePreset | null;
  onRunAll: (ids: string[]) => void;
  onCancelBind: () => void;
  onCommit: (taskDraft?: TaskConfig) => Promise<boolean>;
  onChangeSchedule: (id: string, patch: Partial<Schedule>) => void;
  onRun: (task: TaskConfig, force?: boolean) => Promise<void>;
  onRemove: (task: TaskConfig) => void;
  onBind: (task: SiteCheckinTask, mode: "bind" | "reauth") => void;
  onUnbind: (task: SiteCheckinTask) => void;
  onSetCloud: (task: TaskConfig, enabled: boolean) => Promise<void>;
  /** 超额引导里的「管理名额」跳到云端中心（带上原任务，付款后回到它） */
  onViewCloud?: (task: TaskConfig) => void;
  /** 「升级会员」就地弹出会员升级弹框（传入原任务时到账后回到它；不传用于新建任务弹窗里的入口） */
  onUpgradeMember?: (task?: TaskConfig) => void;
  /** 会员升级弹框是否正开着：新建任务弹窗要暂停自己的 Esc 监听，免得一次关闭两层 */
  upgrading?: boolean;
  cloud: CloudCtl;
  confirmRemove: string | null;
  confirmOrphan: string | null;
  onCreateTaskFor: (connection: SiteConnection) => void;
  onRemoveConnection: (connection: SiteConnection) => void;
  onNotify: Notify;
  onRunRemote: (deviceId: number, taskId: string) => Promise<void>;
  /** 概览卡右上角的角色舞台（由应用壳层传入，设计稿不传） */
  pet?: ReactNode;
  /** 当前需要用户处理的短句，供首页角色气泡显示；没有待处理事项时为空 */
  onPendingChange?: (items: string[]) => void;
}

/** 任务计划：新建任务弹窗、任务卡列表、以及「有授权但没任务在用」的站点账号 */
export default function PlanView({
  focusTask, accounts,
  active,
  tasks,
  handoffs,
  connections,
  status,
  last,
  sky, logs,
  onOpenLogs,
  onViewLog,
  running,
  runningTaskId = null,
  templates,
  onTemplates,
  showAddTask,
  onOpenCloud, onOpenAddTask, onFinishCloud,
  onCloseAddTask,
  newCheckin,
  onNewCheckin,
  onAddTask,
  onReload,
  onConfirmManual,
  onCreateCheckin,
  checkinForm,
  taskPreset,
  onRunAll,
  onCancelBind,
  onCommit,
  onChangeSchedule,
  onRun,
  onRemove,
  onBind,
  onUnbind,
  onSetCloud,
  onViewCloud,
  onUpgradeMember,
  upgrading = false,
  cloud,
  confirmRemove,
  confirmOrphan,
  onCreateTaskFor,
  onRemoveConnection,
  onNotify,
  onRunRemote,
  pet,
  onPendingChange,
}: Props) {
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const [batch, setBatch] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [dock, setDock] = useState<HTMLDivElement | null>(null);
  const day = useLocalDay();
  const replay = usePlanReplay(logs);
  const notice = replay.notice;
  const dailyDay = useLocalDay("Asia/Shanghai");
  const { byTask } = useMemo(() => latestRuns(logs), [logs]);
  const statusOf = useMemo(() => new Map(status?.tasks.map(t => [t.task_id, t])), [status?.tasks]);
  const dashboard = useMemo(() => {
    const data = cloud.dashboard;
    if (!cloud.cloud?.logged_in || !data) return null;
    // 保留同一账号最近的回执，但离线时不把缓存时间当作下次执行承诺。
    return cloud.dashboardError
      ? { ...data, tasks: data.tasks.map(t => ({ ...t, next_run_at: null })) } : data;
  }, [cloud.cloud?.logged_in, cloud.dashboard, cloud.dashboardError]);
  const device = cloud.cloud?.device_id ?? null;
  const cloudData = useMemo(() => snapshots(dashboard), [dashboard]);
  const orphans = useMemo(
    () => connections.filter(c => !tasks.some(t => t.kind === "site-checkin" && t.connection === c.id)),
    [connections, tasks],
  );
  const remote = (dashboard?.tasks ?? []).filter(t => t.executor === "cloud" && t.device_id !== device);
  const hasTasks = tasks.length + remote.length > 0;
  const [showHint, setShowHint] = useState(false);
  const event = useMemo(() => {
    if (cloud.cloud?.logged_in || !logs.length) return null;
    const ids = new Set(tasks.filter(t => !t.cloud && (t.kind === "zepp-step"
      || (t.kind === "daily-checkin" && !t.site.startsWith("agentrouter")))).map(t => t.id));
    const last = logs.find(log => !log.system_event && !log.id.startsWith("cloud-") && ids.has(log.task_id));
    return last && (last.trigger === "补跑" || last.success > 0) ? last : null;
  }, [cloud.cloud?.logged_in, logs, tasks]);
  // 仅在有真实本地回执时邀请，每周至多一次。关闭后本机不再提示。
  useEffect(() => {
    if (!active || !event || !cloud.cloud || showAddTask) return;
    try {
      const last = localStorage.getItem("tb.cloudHint");
      if (last === "off" || localStorage.getItem("tb.cloudHint.event") === event.id || (last && Date.now() - Number(last) < 7 * 86400000)) return;
      localStorage.setItem("tb.cloudHint", String(Date.now()));
      localStorage.setItem("tb.cloudHint.event", event.id);
      setShowHint(true);
    } catch { /* 无法记录频率时不展示 */ }
  }, [active, event, cloud.cloud, showAddTask]);
  const firstUse = !hasTasks && replay.events.length === 0;
  const [collapsed, setCollapsed] = useState(false);
  const compact = collapsed && !replay.reviewing;
  const search = query.trim().toLowerCase();
  const match = (text: string) => text.toLowerCase().includes(search);
  const localRows = tasks.map(task => {
    const snapshot = task.cloud ? cloudData.get(taskKey(device, task.id)) : undefined;
    const site = task.kind === "site-checkin" ? checkinAuth(task, connections) : null;
    const account = site && site.state !== "unbound" ? site.connection.account_label
      : task.kind === "zepp-step" ? zeppAccountLabel(task, accounts) : "";
    const { pending } = siteVerification(task, site);
    const runnable = !handoffs?.[task.id]?.pending && !pending && taskCanRun(task, accounts, connections);
    const zeppBlocked = task.kind === "zepp-step" && zeppAccountState(task, accounts)?.state !== "bound";
    const resultAccount = task.kind === "zepp-step" ? zeppResultAccount(task, accounts) : account;
    const result = taskResult(task, byTask.get(task.id), snapshot,
      task.kind === "daily-checkin" ? task.name : resultAccount,
      task.kind === "daily-checkin" ? dailyDay : day, status?.pending_checkins);
    // 一条任务只报最要紧的那件待处理事项，气泡里不用罗列一串
    let attention: string | null = null;
    if (handoffs?.[task.id]?.pending) attention = null;
    else if (site && site.state !== "bound") attention = site.state === "reauth" ? "需要重新授权" : "还没绑定站点账号";
    else if (task.enabled) {
      if (pending) attention = "等待首次核对";
      else if (task.kind === "manual-checkin" && task.confirmed_day !== day) attention = "今天还没确认";
      else if (zeppBlocked) attention = "账号不可用";
      else if (statusOf.get(task.id)?.has_retry) attention = null;
      else if (result.attention) attention = "需要查看";
    }
    const problem = attention !== null;
    return { task, snapshot, result, runnable, cloud: task.cloud, enabled: task.enabled, problem, attention, matches: match(task.name + " " + account) };
  });
  const anyRunnable = localRows.some(row => row.runnable);
  const remoteRows = remote.map(task => {
    const snapshot = cloudData.get(taskKey(task.device_id, task.local_id));
    const info = cloudProgress(snapshot);
    const problem = info.attention;
    return { task, snapshot, info, cloud: true, enabled: task.enabled, problem,
      attention: problem ? "云端任务需要处理" : null,
      matches: match([task.name, task.device_name, snapshot?.run?.account].join(" ")) };
  });
  // 待处理事项：首页角色旁的气泡只报用户需要留意的几项，不打断当前操作
  const pendingItems = [
    ...localRows.flatMap(row => row.attention ? [`「${row.task.name}」${row.attention}`] : []),
    ...remoteRows.flatMap(row => row.attention ? [`「${row.task.name}」${row.attention}`] : []),
  ];
  const pendingKey = pendingItems.join("\u0001");
  const pendingRef = useRef(onPendingChange);
  pendingRef.current = onPendingChange;
  useEffect(() => {
    pendingRef.current?.(pendingKey ? pendingKey.split("\u0001") : []);
  }, [pendingKey]);
  type Row = typeof localRows[number] | typeof remoteRows[number];
  const include = (row: Row, mode: Filter) => mode === "all" || (mode === "cloud" ? row.cloud : mode === "local" ? !row.cloud : mode === "paused" ? !row.enabled : row.problem);
  const visible = (row: Row) => row.matches && include(row, filter);
  const localVisible = localRows.filter(row => row.task.id === editing || visible(row));
  const remoteVisible = remoteRows.filter(visible);
  function reset() { setQuery(""); setFilter("all"); }
  function receipt(key: string) {
    return { selected: key === selected, dock, toggle: () => setSelected(current => current === key ? null : key) };
  }
  function locate(key: string) {
    reset();
    setSelected(key);
    requestAnimationFrame(() => {
      const result = document.querySelector<HTMLButtonElement>('.task-result[aria-expanded="true"]');
      result?.focus({ preventScroll: true });
      const inline = document.querySelector<HTMLElement>(".task > .task-receipt");
      (inline ?? result)?.scrollIntoView?.({ block: "center" });
    });
  }
  useEffect(() => {
    if (!focusTask) return;
    setSelected(null);
    setFilter(focusTask.attention ? "attention" : focusTask.cloud ? "cloud" : "all");
    setQuery("");
    if (focusTask.attention) {
      const frame = requestAnimationFrame(() => document.querySelector<HTMLButtonElement>("#view-plan .task-filter [aria-pressed=true]")?.focus());
      return () => cancelAnimationFrame(frame);
    }
    if (!focusTask.id) return;
    const frame = requestAnimationFrame(() => {
      const row = [...document.querySelectorAll<HTMLElement>("[data-task-id]")].find(e => e.dataset.taskId === focusTask.id);
      row?.scrollIntoView?.({ block: "center" });
      row?.querySelector<HTMLButtonElement>(".task-name")?.focus({ preventScroll: true });
      if (row) highlightTask(row);
    });
    return () => cancelAnimationFrame(frame);
  }, [focusTask]);

  return (
    <PlanFrame active={active} mode={replay.reviewing ? "replay" : compact ? "compact" : "plan"}
      tasks={tasks} filter={filter} search={search} rows={[
        ...localVisible.map(({ task, result, snapshot }) => ({
          key: taskKey(null, task.id), enabled: task.enabled,
          next: task.cloud ? snapshot?.task?.next_run_at : statusOf.get(task.id)?.next_run.split("（")[0],
          cloud: result.useCloudResult && result.summary === result.info.label ? result.info : undefined,
          run: snapshot?.run,
        })),
        ...remoteVisible.map(({ task, info, snapshot }) => ({ key: "remote:" + taskKey(task.device_id, task.local_id),
          enabled: task.enabled, next: task.next_run_at, cloud: info, run: snapshot?.run })),
      ]}>
      {firstUse && <h1 id="plan-heading" className="workspace-title">计划</h1>}
      {!firstUse && <div className="page-head">
        <div className="plan-title"><h1 id="plan-heading">任务概览</h1>
          <div className="plan-modes" role="group" aria-label="概览视图">
            <button aria-pressed={!replay.reviewing} onClick={() => replay.choose(false)}><CalendarClock size={16} />今日计划</button>
            <button aria-pressed={replay.reviewing} onClick={() => replay.choose(true)}>
              <History size={16} />执行回放<small title="最近可回放的记录数">{replay.events.length}</small>
            </button>
          </div>
          {!replay.reviewing && <button className="timeline-toggle icon-btn" aria-expanded={!compact}
            aria-label={compact ? "展开时间轴" : "收起时间轴"} title={compact ? "展开时间轴" : "收起时间轴"}
            onClick={() => setCollapsed(!collapsed)}>
            <ChevronUp size={16} />
          </button>}
          {notice ? <button className="replay-new" onClick={replay.openLatest}
            title={replayName(notice) + " · " + runSummary(notice)}>
            <Play size={13} />新结果<span> · {replayName(notice)}</span>
          </button> : <time dateTime={day}>{new Date(day + "T12:00:00").toLocaleDateString("zh-CN", { month: "long", day: "numeric", weekday: "long" })}</time>}
        </div>
        {hasTasks && <div className="page-actions">
          <button className="btn btn-primary" aria-haspopup="dialog" onClick={() => onOpenAddTask()}>
            <Plus size={16} aria-hidden="true" />
            新建任务
          </button>
          <button
            className="btn btn-ghost"
            onClick={() => setBatch(true)}
            disabled={running || !anyRunnable}
            title={anyRunnable ? undefined : "暂无可执行的本机任务"}
          >
            {running ? <span className="spinner" aria-hidden="true" /> : <Play size={16} aria-hidden="true" />}
            {running ? "执行中…" : "执行本机任务"}
          </button>
        </div>}
      </div>}

      <div className="schedule-pet-anchor" data-compact={compact} data-first-use={firstUse}>
        {!firstUse && <ScheduleOverview active={active} sky={sky} status={status} tasks={tasks} remote={remote} device={device} cloudData={cloudData} last={last} handoffs={handoffs} showBrandMarkers onLocate={locate}
          replay={replay.reviewing ? <Replay key={replay.focusId} events={replay.events} receipts={replay.receipts} active={active}
            taskFor={id => localRows.find(row => row.task.id === id)}
            back={() => replay.choose(false)} onLocate={id => locate(taskKey(null, id))} onViewLog={onViewLog}
            onOpenLogs={replay.more ? onOpenLogs : undefined} onLatest={notice ? replay.markSeen : undefined} /> : null} />}
        {/* 编辑预览有独立的玥玥，抽屉打开时释放背景播放器。 */}
        {editing && localVisible.some(row => row.task.id === editing) ? null : pet}
      </div>
      {showHint && event && onOpenCloud && <div className="trial-hint"><Cloud size={15} />
        <span>{event.trigger === "补跑" ? "本次任务在启动后补跑。" : "本地任务执行成功。"}想让电脑关机后也能执行？</span>
        <button className="secondary-link" onClick={() => { setShowHint(false); onOpenCloud(); }}>了解云端</button>
        <button className="btn btn-ghost btn-sm" aria-label="不再提示云端托管" onClick={() => { setShowHint(false); try { localStorage.setItem("tb.cloudHint", "off"); } catch { /* 本次已关闭 */ } }}><X size={14} /></button>
      </div>}
      {cloud.dashboardError && <div className="secondary-alert" role="status">
        <span>云端刷新失败{cloud.dashboardAt ? " · 上次更新 " + new Date(cloud.dashboardAt).toLocaleString() : ""}</span>
        <button className="btn btn-ghost btn-sm" disabled={cloud.refreshing} onClick={() => void cloud.refreshDashboard()}>
          {cloud.refreshing ? "刷新中…" : "重新获取"}
        </button>
      </div>}
      {batch && <BatchPreview tasks={tasks} running={running} close={() => setBatch(false)} run={onRunAll} />}
      <section className="list-section" aria-label="任务列表">
        {hasTasks && <div className="task-list-toolbar">
          <div className="task-filter" role="group" aria-label="筛选任务">
            {filters.map(([value, label]) => {
              const count = [...localRows, ...remoteRows].filter(row => include(row, value)).length;
              return <button key={value} type="button" aria-pressed={filter === value} data-count={count} data-filter={value}
                aria-label={label + " " + count + " 项"} onClick={() => { setFilter(value); setSelected(null); }}>{label}</button>;
            })}
          </div>
          <label className="task-search"><Search size={15} /><input type="search" value={query} placeholder="搜索任务或账号" aria-label="搜索任务或账号" onChange={e => { setQuery(e.target.value); setSelected(null); }} /></label>
        </div>}
        <div className="plan-workspace">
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
              <span>任务 / 账号</span><span>下次执行 / 计划</span><span>状态 / 最近结果</span><span>操作</span>
            </div>
          )}
          {localVisible.length + remoteVisible.length === 0 && (
            // 保留入口节点，以便关闭新建弹窗后恢复焦点。
            <div className="empty" hidden={showAddTask}>
              {hasTasks && <CalendarClock size={24} aria-hidden="true" />}
              <strong>{hasTasks ? filter === "attention" && !query ? "已全部处理" : "没有符合筛选条件的任务" : "还没有任务"}</strong>
              <span>{hasTasks ? "清除筛选后查看全部任务。" : "选择第一项计划，本地执行无需登录。"}</span>
              {hasTasks ? (
                <button type="button" className="btn btn-ghost btn-sm" onClick={reset}>
                  显示全部任务
                </button>
              ) : (
                <>
                <div className="trial-shortcuts">
                  <button type="button" onClick={() => onOpenAddTask({kind:"daily-checkin", dailySite:"workbuddy"})}><Sparkles />AI 签到</button>
                  <button type="button" onClick={() => onOpenAddTask({kind:"zepp-step"})}><Footprints />步数同步</button>
                  <button type="button" onClick={() => onOpenAddTask({kind:"manual-checkin"})}><Bell />手动提醒</button>
                </div>
                <div className="trial-actions">
                <button type="button" className="btn btn-primary btn-sm" aria-haspopup="dialog" onClick={() => onOpenAddTask()}>
                  <Plus size={14} aria-hidden="true" />新建任务
                </button>
                {onOpenCloud && <button className="secondary-link" onClick={onOpenCloud}>关机也能执行 · 了解云端</button>}
                </div></>
              )}
            </div>
          )}
          {localVisible.map(({ task, snapshot, result }) => (
            <TaskCard
              key={task.id}
              receipt={receipt(taskKey(null, task.id))}
              task={task}
              onDrawerChange={open => setEditing(open ? task.id : null)}
              accounts={accounts}
              tasks={tasks}
              snapshot={snapshot}
              resultState={result}
              record={byTask.get(task.id)}
              onViewLog={onViewLog}
              handingOff={handoffs?.[task.id]?.pending}
              status={statusOf.get(task.id)}
              running={running}
              runningTaskId={runningTaskId}
              connections={connections}
              templates={templates}
              binding={status?.binding != null}
              onCopy={copy => onOpenAddTask({kind:copy.kind, copy, dailySite:copy.kind==="daily-checkin"?copy.site:undefined})}
              onEditAuth={item => { if(item.kind==="daily-checkin") onOpenAddTask({kind:item.kind,dailySite:item.site,targetId:item.id}) }}
              onCommit={onCommit}
              onChangeSchedule={(patch) => onChangeSchedule(task.id, patch)}
              onRun={(force) => onRun(task, force)}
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
              onViewCloud={onViewCloud}
              onUpgrade={onUpgradeMember}
              removeArmed={confirmRemove === task.id}
              onNotify={onNotify}
            />
          ))}
          {remoteVisible.map(({ task, snapshot }) => (
            <RemoteTask key={taskKey(task.device_id, task.local_id)} receipt={receipt("remote:" + taskKey(task.device_id, task.local_id))} task={task} snapshot={snapshot} onRun={onRunRemote} />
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
                const brand = siteBrand(connection.template);
                return (
                  <div className="orphan" key={connection.id}>
                    {brand ? <SiteLogo brand={brand} size="sm" /> : <KeyRound size={16} aria-hidden="true" />}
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
          <div className="receipt-dock" ref={setDock} />
        </div>
      </section>

      {showAddTask && (
        <TaskCreateModal
          logs={logs}
          cloud={cloud}
          onFinishCloud={onFinishCloud}
          accounts={accounts}
          tasks={tasks}
          templates={templates}
          onTemplates={onTemplates}
          newCheckin={newCheckin}
          onNewCheckin={onNewCheckin}
          onAddTask={onAddTask}
          onReload={onReload}
          onCreateCheckin={onCreateCheckin}
          onClose={onCloseAddTask}
          onNotify={onNotify}
          checkinForm={checkinForm}
          preset={taskPreset}
          batchCreate={cloud.dashboard?.membership?.entitlements.batch_create ?? true}
          onUpgrade={onUpgradeMember ? () => onUpgradeMember() : undefined}
          upgrading={upgrading}
        />
      )}
    </PlanFrame>
  );
}
