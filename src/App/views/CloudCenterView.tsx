import { useEffect, useRef, useState } from "react";
import { usePageScene } from "../../agent/pageCompanion";
import "./secondary.css";
import "./cloudOverview.css";
import type { LogTarget } from "./LogsView";
import { openUrl } from "@tauri-apps/plugin-opener";
import { cloudLabel, cloudProgress, nextCloudTime, snapshots, taskKey, type CloudTask } from "../../planState";
import { triggerLabel } from "../../api/labels";
import { api, type AppCloudDashboard } from "../../api";
import { ChevronRight, ChevronDown, Cloud, Monitor, Clock3, CalendarClock, CircleAlert, RefreshCw, ShieldCheck, LogOut } from "lucide-react";
import TrialPanel, { trialBlocked } from "./TrialPanel";
import CloudAccess from "./CloudAccess";
import CloudAdminView from "./CloudAdminView";
import MembershipSummary from "./MembershipSummary";
import type { MembershipOpenTarget } from "./membershipModel";
import CloudInsecureNotice from "../CloudInsecureNotice";
import type { CloudCtl } from "../useCloud";
import {
  addIgnoredMany,
  isIgnored,
  isIssue,
  issueStorageKey,
  loadIgnored,
  pruneIgnored,
  saveIgnored,
  serverSupportsIssueAcks,
  visibleIssues,
  type IgnoredIssues,
  type IssueKind,
} from "./cloudIssues";

type Section = "overview" | "tasks" | "devices" | "runs" | "jobs";

const SECTIONS: { id: Section; label: string }[] = [
  { id: "overview", label: "概览" },
  { id: "tasks", label: "任务列表" },
  { id: "devices", label: "设备" },
  { id: "runs", label: "执行记录" },
  { id: "jobs", label: "调度诊断" },
];

function time(ts: number | null | undefined) {
  return ts ? new Date(ts * 1000).toLocaleString() : "从未连接";
}

function ResultBadge({ status, label }: { status: string; label?: string }) {
  const issue = isIssue(status);
  const extra: Record<string, string> = { refused: "站点拒绝", "site-rejected": "站点异常", "quota-full": "配额已用完" };
  return <span className={"secondary-badge " + (issue ? "is-error" : "")}>
    {issue && <CircleAlert size={14} aria-hidden="true" />}{extra[status.replace(/_/g, "-")] ?? label ?? cloudLabel(status)}
  </span>;
}

interface Props {
  active: boolean;
  localCount?: number;
  onReturnLocal?: () => Promise<void>;
  onCreateCloud?: () => void;
  cloud: CloudCtl;
  onViewCloudTasks?: () => void;
  /** 云端登录/注册结果的全局提示（成功/失败） */
  onNotify?: (msg: string, tone?: "info" | "error") => void;
  /** 从侧栏重新进入云端时回到概览。 */
  focusSignal?: number;
  managing?: boolean;
  /** 打开本机统一执行日志；由父组件接线后，云端记录也能回到同一查看入口 */
  onOpenLogs?: (run?: LogTarget["cloudRun"]) => void;
  /** 打开会员中心弹框：会员操作（套餐、订单、推荐、通知、兑换、续费）统一在弹框里完成 */
  onOpenMembership: (target: MembershipOpenTarget) => void;
}

export default function CloudCenterView({ active, cloud, localCount = 0, onReturnLocal, onCreateCloud, onViewCloudTasks, onNotify, focusSignal = 0, managing, onOpenLogs, onOpenMembership }: Props) {
  const state = cloud.cloud;
  const dashboard = state?.account_email && cloud.dashboard?.email !== state.account_email ? null : cloud.dashboard;
  const sections = SECTIONS;
  const [deviceId, setDeviceId] = useState<number | null>(null);
  const [issuesOnly, setIssuesOnly] = useState(false);
  const [current, setSection] = useState<Section>("overview");
  const loading = cloud.refreshing;
  const [signOutError, setError] = useState("");
  const accountKey = issueStorageKey(
    state?.origin || state?.default_origin,
    dashboard?.email || state?.account_email,
  );
  const [ignored, setIgnored] = useState<IgnoredIssues>(() => loadIgnored(window.localStorage, accountKey));
  useEffect(() => {
    setIgnored(loadIgnored(window.localStorage, accountKey));
  }, [accountKey]);
  const error = signOutError || cloud.dashboardError;
  const needsLogin = /登录|会话|401/i.test(cloud.dashboardError ?? "");
  const panelRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!focusSignal) return;
    setSection("overview");
  }, [focusSignal]);

  function selectSection(next: Section, issues = false, device: number | null = null) {
    setIssuesOnly(issues);
    setDeviceId(device);
    setSection(next);
    // 切换分区后主滚动区回到顶部，新内容从头看
    const scroller = panelRef.current?.closest<HTMLElement>(".app-main");
    if (scroller) scroller.scrollTop = 0;
    document.getElementById(`cloud-tab-${next}`)?.focus();
  }

  function onNavKey(event: React.KeyboardEvent<HTMLElement>) {
    const index = sections.findIndex((item) => item.id === current);
    let next = index;
    if (event.key === "ArrowRight") next = (index + 1) % sections.length;
    else if (event.key === "ArrowLeft") next = (index - 1 + sections.length) % sections.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = sections.length - 1;
    else return;
    event.preventDefault();
    selectSection(sections[next].id);
  }

  function refresh() {
    setError("");
    void cloud.refreshDashboard();
  }

  function openWebConsole(report?: Record<string, string>) {
    const origin = (state?.origin || state?.default_origin || "").replace(/\/+$/, "");
    if (!origin) {
      setError("尚未配置云端地址，无法打开网页控制台");
      return;
    }
    setError("");
    const path = report ? "/admin/report?" + new URLSearchParams(report) : "/admin";
    void openUrl(origin + path).catch((e) => setError(String(e)));
  }

  async function signOut() {
    if (!window.confirm("退出不会更改已托管任务或本机计划。确认退出吗？")) return;
    try {
      await cloud.logout();
      setError("");
      selectSection("overview");
    } catch (e) {
      setError(String(e));
    }
  }

  const accountReady = cloud.cloud?.logged_in && !needsLogin;
  const showLogin = !accountReady;
  const byTask = snapshots(dashboard);
  // 暂停的云端任务仍会保留在同步列表，但不应被概览统计成“正在执行”。
  const trial = dashboard?.membership?.trial;
  const blocked = trialBlocked(trial);
  const [returning, setReturning] = useState(false);
  async function restore() {
    if (!onReturnLocal || returning) return;
    setReturning(true);
    setError("");
    try { await onReturnLocal(); } catch (e) { setError(String(e)); } finally { setReturning(false); }
  }
  const hosted = blocked ? [] : dashboard?.tasks.filter(t => t.executor === "cloud" && t.enabled) ?? [];
  const quota = dashboard?.cloud_run_quota;
  const tasks = dashboard?.tasks.filter(t => deviceId == null || t.device_id === deviceId) ?? [];
  const jobs = dashboard?.jobs ?? [];
  const runs = dashboard?.runs ?? [];
  const jobIssues = jobs.filter(job => isIssue(job.status));
  const runIssues = runs.filter(run => isIssue(run.outcome));
  const visible = visibleIssues({ runs, jobs, ignored, now: Date.now() });
  const visibleRuns = visible.runs;
  const visibleJobs = visible.jobs;
  const visibleTotal = visibleRuns.length + visibleJobs.length;
  const serverAcks = serverSupportsIssueAcks(runs, jobs);
  const devices = new Map(dashboard?.devices.map(d => [d.id, d.name]));
  const stale = !!(error || state?.last_error || !state?.last_sync);
  const disconnected = accountReady && !!(error || state?.last_error);
  usePageScene(active, "cloud", cloud.syncing ? "syncing" : disconnected ? "offline" : "cloud", current,
    disconnected && !cloud.syncing ? "请检查云端连接" : undefined);

  /** 忽略只隐藏概览提醒，不删记录、不影响调度；新服务端同时写确认，换设备也生效。 */
  function dismissIssues(items: { kind: IssueKind; id: string }[]) {
    if (!items.length) return;
    setIgnored(prev => {
      const next = pruneIgnored(addIgnoredMany(prev, items), runs, jobs);
      saveIgnored(window.localStorage, accountKey, next);
      return next;
    });
    if (serverAcks) void api.ackAppCloudIssues(items).catch(() => {});
  }


  function taskTitle(task: CloudTask) {
    const id = task.device_id;
    if (task.executor !== "cloud" || id == null || !onViewCloudTasks) return <strong>{task.name}</strong>;
    return <button className="secondary-link" onClick={onViewCloudTasks}>{task.name}</button>;
  }

  // 任务编号只在来源设备内唯一。跳转时保留显示名，避免后续同步改变回执归属。
  function origin(row: { device_id?: number | null; task_local_id: string }) {
    const id = row.device_id;
    const task = id == null ? undefined : byTask.get(taskKey(id, row.task_local_id))?.task;
    const device = id == null ? "来源设备未知" : devices.get(id) ?? task?.device_name ?? "设备 " + id;
    return { task, device };
  }

  function receipt(run: AppCloudDashboard["runs"][number]) {
    const { task, device } = origin(run);
    return { ...run, taskName: task?.name || "未知任务", deviceName: device };
  }

  function recordTitle(row: { device_id?: number | null; task_local_id: string }) {
    const { task, device } = origin(row);
    return <div>{task ? taskTitle(task) : <strong>未知任务</strong>}
      <small> · {device}{!task && " · 编号 " + row.task_local_id}</small>
    </div>;
  }

  const daily = dashboard?.membership?.usage.daily_cloud_runs ?? quota;
  const now = Date.now() / 1000;
  const upcoming = hosted.filter(t => t.next_run_at != null && t.next_run_at > now)
    .sort((a, b) => a.next_run_at! - b.next_run_at!)[0];
  const latest = runs.reduce<typeof runs[number] | undefined>((last, run) =>
    !last || run.created_at > last.created_at ? run : last, undefined);

  const issueToggle = <button className="btn btn-ghost btn-sm" aria-pressed={issuesOnly} onClick={() => setIssuesOnly(!issuesOnly)}>
    {issuesOnly ? "查看全部" : "只看异常"}
  </button>;

  if (managing && dashboard?.is_admin && dashboard.admin_api && !showLogin) {
    return (
      <section className="secondary" id="view-cloud" aria-label="管理">
        {error && <p className="secondary-alert" role="alert">{error}</p>}
        {state?.insecure && <CloudInsecureNotice />}
        <CloudAdminView key={accountKey} onSessionExpired={cloud.reload} onRefresh={refresh} openReport={openWebConsole} />
      </section>
    );
  }

  return (
    <section className="secondary" id="view-cloud" hidden={!active} aria-labelledby="cloud-center-heading">
      <div className="page-head cloud-center-head">
        <div>
          <h1 className="workspace-title" id="cloud-center-heading">云端中心</h1>
        </div>
        {accountReady && (
          <div className="cloud-center-actions">
            {state?.paired && <button className="btn btn-ghost btn-sm" title="把本机任务计划同步到云端" onClick={cloud.sync} disabled={cloud.busy || loading} aria-busy={cloud.syncing}>{cloud.syncing ? "正在同步…" : "同步本机计划"}</button>}
            <button className="btn btn-ghost btn-sm" title="重新读取云端状态、任务和记录" onClick={() => void refresh()} disabled={loading} aria-busy={loading}>
              <RefreshCw size={14} aria-hidden="true" />{loading ? "刷新云端中…" : "刷新云端"}
            </button>
            <details className="cloud-session" onBlur={e => {
              if (!e.currentTarget.contains(e.relatedTarget)) e.currentTarget.open = false;
            }} onKeyDown={e => {
              if (e.key === "Escape") {
                e.currentTarget.open = false;
                e.currentTarget.querySelector("summary")?.focus();
              }
            }}>
              <summary className="btn btn-ghost btn-sm">账号选项<ChevronDown size={14} /></summary>
              <button className="btn btn-ghost btn-sm" onClick={e => {
                e.currentTarget.closest("details")!.open = false;
                void signOut();
              }} disabled={cloud.busy}><LogOut size={14} />退出账号</button>
            </details>
          </div>
        )}
      </div>

      {state?.revoked_notice && <p className="secondary-alert" role="alert">{state.revoked_notice}</p>}
      {!state ? <div className="panel cloud-center-empty" role="status">
        {cloud.msg?.text || "正在读取云端连接状态…"} <button className="btn btn-ghost btn-sm" onClick={cloud.reload}>重新读取</button>
      </div> : showLogin || !state.paired ? (
        active && <CloudAccess cloud={cloud} expired={needsLogin} onNotice={(text) => onNotify?.(text)} onConnected={() => {
          setError("");
          if (needsLogin) void refresh();
        }} />
      ) : (
        <>
          <div className={"panel cloud-account-strip" + (stale ? " is-stale" : " is-connected")} aria-label="云端连接状态">
            <div className="cloud-account-identity">
              <span className={stale ? "cloud-status-dot is-stale" : "cloud-status-dot"} aria-hidden="true" />
              <strong>{dashboard?.email || state.account_email}</strong>
              {dashboard && <span className="tag">{dashboard.is_admin ? "管理员" : "普通账号"}</span>}
            </div>
            <div className="cloud-account-meta">
              <span><strong>{state.device_name || "此设备"}</strong>{stale ? " · 等待同步" : " · 已连接"}</span>
              <span>最近同步 {cloud.time(state.last_sync)}</span>
            </div>
          </div>
          {state.last_error && <div className="secondary-alert" role="alert">同步失败，{state.last_error}</div>}
          {state.cred_error && <div className="secondary-alert" role="alert"><span>云端登录信息没有更新，{state.cred_error}</span>
            <button className="btn btn-ghost btn-sm" disabled={cloud.busy} onClick={cloud.retryCreds}>重新上传</button>
          </div>}
          {cloud.msg && <p className={"cloud-msg cloud-msg-" + cloud.msg.kind} role={cloud.msg.kind === "error" ? "alert" : "status"}>{cloud.msg.text}</p>}
          {cloud.cloud?.insecure && <CloudInsecureNotice />}
          <nav className="cloud-section-nav" role="tablist" aria-label="云端中心分区" onKeyDown={onNavKey}>
            {sections.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                id={`cloud-tab-${item.id}`}
                aria-selected={current === item.id}
                aria-controls={`cloud-panel-${item.id}`}
                tabIndex={current === item.id ? 0 : -1}
                onClick={() => selectSection(item.id)}
              >
                {item.label}
              </button>
            ))}
          </nav>
          <div
            key={current}
            className="cloud-tab-panel"
            id={`cloud-panel-${current}`}
            role="tabpanel"
            aria-labelledby={`cloud-tab-${current}`}
            ref={panelRef}
            tabIndex={0}
          >
          {error && <p className="secondary-alert" role="alert">{error}{dashboard && " · 以下为上次获取的数据"}</p>}
          {loading && !dashboard ? <div className="panel cloud-center-empty">正在读取云端信息…</div> : null}
          {dashboard && current === "overview" && (
            <div className="workspace-cloud">
              {trial && trial.state !== "paid" && <TrialPanel trial={trial} stats={dashboard.membership?.achievements}
                localCount={localCount} returning={returning} create={onCreateCloud}
                upgrade={() => onOpenMembership("plans")} restore={restore} />}
              <div className="panel workspace-devices" aria-label="云端运行概览">
                <button title={"共同步 " + dashboard.tasks.length + " 项"} onClick={onViewCloudTasks ?? (() => selectSection("tasks"))}>
                  <span><Cloud size={16} />云端计划</span><b>已启用 {hosted.length} 项</b>
                </button>
                <button onClick={() => selectSection("runs")} title={daily ? [daily.timezone, daily.reset_at && time(daily.reset_at) + " 重置"].filter(Boolean).join(" · ") : undefined}>
                  <span><Clock3 size={16} />今日执行</span><b>{daily ? daily.used + " / " + daily.limit : "未提供"}</b>
                </button>
                <button onClick={() => selectSection("devices")}>
                  <span><Monitor size={16} />连接设备</span><b>{dashboard.devices.length} 台</b>
                </button>
                <button onClick={() => selectSection("tasks")} title={stale ? undefined : upcoming?.name}>
                  <span><CalendarClock size={16} />下次执行</span>
                  <b>{blocked ? "托管已暂停" : stale ? "待同步" : upcoming ? nextCloudTime(upcoming.next_run_at) : hosted.length ? "待调度" : "暂无计划"}</b>
                </button>
              </div>
              {visibleTotal === 0 && <div className="cloud-healthy"><ShieldCheck size={16} />近期异常：暂无</div>}
              {visibleTotal > 0 && <div className="workspace-issue issue-board" role="group" aria-label="近期异常">
                <div className="issue-board-head">
                  <CircleAlert size={18} aria-hidden="true" />
                  <strong>近期异常 {visibleTotal} 条</strong>
                  <small>近 72 小时内未恢复的异常</small>
                  <button
                    className="btn btn-ghost btn-sm"
                    onClick={() => dismissIssues([
                      ...visibleRuns.map(run => ({ kind: "run" as const, id: run.id })),
                      ...visibleJobs.map(job => ({ kind: "job" as const, id: job.id })),
                    ])}
                  >全部忽略</button>
                </div>
                {visibleJobs.length > 0 && <div className="issue-row issue-job-summary">
                  <span>云端作业 · {visibleJobs.length} 条异常</span>
                  <button className="btn btn-ghost btn-sm" onClick={() => selectSection("jobs", true)}>定位作业</button>
                </div>}
                {visibleRuns.slice(0, 3).map(receipt).map(run => <div className="issue-row" key={run.id} data-issue-kind="run" data-issue-id={run.id}>
                  <CircleAlert size={16} aria-hidden="true" />
                  <div><b>{run.taskName} · {run.detail || run.outcome_label || cloudLabel(run.outcome)}</b>
                    <small>{run.deviceName}{run.account && " · " + run.account} · {time(run.created_at)}</small></div>
                  {onOpenLogs && <button className="btn btn-sm btn-ghost" onClick={() => onOpenLogs(run)}>查看回执 <ChevronRight size={14} /></button>}
                  <button
                    className="btn btn-sm btn-ghost"
                    data-dismiss-kind="run"
                    data-dismiss-id={run.id}
                    onClick={() => dismissIssues([{ kind: "run", id: run.id }])}
                  >忽略</button>
                </div>)}
                {runIssues.length > 1 && <button className="btn btn-sm btn-ghost" onClick={() => selectSection("runs", true)}>查看全部异常（{runIssues.length}）</button>}
              </div>}
              <div className="panel cloud-latest">
                <div><small>最近执行</small>
                  <strong>{latest ? receipt(latest).taskName : "暂无执行记录"}</strong>
                </div>
                {latest && <><small>{time(latest.created_at)}</small><ResultBadge status={latest.outcome} label={latest.outcome_label} /></>}
                <button className="btn btn-ghost btn-sm" onClick={() => selectSection("runs")}>全部记录<ChevronRight size={14} /></button>
              </div>
              {dashboard.membership && (
                <MembershipSummary
                  status={dashboard.membership}
                  unread={dashboard.unread_notices ?? 0}
                  focusSignal={focusSignal}
                  onViewTasks={onViewCloudTasks}
                  onViewDevices={() => selectSection("devices")}
                  onOpen={onOpenMembership}
                />
              )}
            </div>
          )}
          {dashboard && current === "tasks" && (
            <div className="panel cloud-list">
              <h2>云端任务 {deviceId != null && <button className="secondary-link" onClick={() => setDeviceId(null)}>{devices.get(deviceId)} × 清除设备筛选</button>}
                {onViewCloudTasks && <button className="btn btn-ghost btn-sm" onClick={onViewCloudTasks}>查看云端计划</button>}
              </h2>
              {tasks.length === 0 ? <p className="cloud-center-empty">尚无同步任务。可在计划页选择云端执行。</p> : tasks.map(task => {
                const progress = cloudProgress(byTask.get(taskKey(task.device_id, task.local_id)));
                return (
                <div className="cloud-list-row" key={String(task.device_id) + "-" + task.local_id}>
                  <div>{taskTitle(task)}
                    <small>{task.device_name ?? "未知设备"} · {blocked && task.executor === "cloud" ? "托管已暂停" : task.enabled ? "已启用" : "已暂停"}{task.device_id !== state.device_id && " · 由来源设备管理"}</small>
                    {!blocked && task.enabled && task.executor === "cloud" && <small>下次执行 {stale ? "待同步" : nextCloudTime(task.next_run_at)}
                      {task.schedule?.times?.length ? " · 计划 " + task.schedule.times.join("、") + " " + (task.timezone ?? "") : ""}</small>}
                    {progress.label && <small className={progress.attention ? "is-error" : ""}>{progress.label} · {time(progress.at)} {progress.retry}</small>}
                  </div>
                  <span className={"tag " + (task.executor === "cloud" ? "tag-cloud" : "")}>{task.executor === "cloud" ? blocked ? "云端已暂停" : "云端执行" : "本机任务镜像"}</span>
                </div>
              );})}
            </div>
          )}
          {dashboard && current === "devices" && (
            <div className="panel cloud-list">
              <h2>已连接设备</h2>
              {dashboard.devices.map(device => {
                const online = !!device.last_seen_at && Date.now() / 1000 - device.last_seen_at < 120;
                return <div className="cloud-list-row" key={device.id}>
                  <div><strong>{device.name} · {device.id === state.device_id ? "当前设备" : "其他设备"}</strong>
                    <small>添加于 {time(device.created_at)} · 最近活动 {time(device.last_seen_at)}</small></div>
                  <span className={"tag " + (online && !stale ? "tag-online" : "")}>{stale ? "待同步" : online ? "在线" : "离线"}</span>
                  <button className="btn btn-ghost btn-sm" onClick={() => selectSection("tasks", false, device.id)}>查看任务</button>
                </div>;
              })}
              {dashboard.devices.length === 0 && <p className="cloud-center-empty">尚无连接设备。</p>}
            </div>
          )}
          {dashboard && current === "runs" && (
            <div className="panel cloud-list">
              <h2>执行记录 <span className="tag">普通查看</span> {issueToggle}</h2>
              <p className="cloud-center-hint">查看排队和重试进度，请前往「调度诊断」。</p>
              {onOpenLogs && <button className="btn btn-ghost btn-sm" onClick={() => onOpenLogs()}>打开统一日志</button>}
              {(issuesOnly ? runIssues : runs).map(run => {
                const ignoredRow = isIgnored(ignored, "run", run.id) || run.acked_at != null;
                return <div className="cloud-list-row" key={run.id} data-issue-kind="run" data-issue-id={run.id} data-ignored={ignoredRow ? "true" : undefined}>
                  <div>{recordTitle(run)}<small>{time(run.created_at)} · {run.trigger_label ?? triggerLabel(run.trigger)}{run.account && " · " + run.account}{run.detail && " · " + run.detail}</small></div>
                  {ignoredRow && <span className="tag">已忽略</span>}
                  <ResultBadge status={run.outcome} label={run.outcome_label} />
                  {onOpenLogs && <button className="btn btn-ghost btn-sm" onClick={() => onOpenLogs(receipt(run))}>在统一日志中查找</button>}
                </div>;
              })}
              {!(issuesOnly ? runIssues : runs).length && <p className="cloud-center-empty">暂无符合条件的执行记录。</p>}
            </div>
          )}
          {dashboard && current === "jobs" && (
            <div className="panel cloud-list">
              <h2>云端作业 <span className="tag">高级诊断</span> {issueToggle}</h2>
              <p className="cloud-center-hint">查看排队、重试和调度状态。</p>
              {(issuesOnly ? jobIssues : jobs).map(job => {
                const ignoredRow = isIgnored(ignored, "job", job.id) || job.acked_at != null;
                return <div className="cloud-list-row" key={job.id} data-issue-kind="job" data-issue-id={job.id} data-ignored={ignoredRow ? "true" : undefined}>
                  <div>{recordTitle(job)}<small>{job.business_day} · 更新于 {time(job.updated_at)}{job.detail && " · " + job.detail}</small>
                    {job.status === "queued" && !!job.attempts && !!job.run_at && <small>下次重试 {time(job.run_at)}</small>}
                  </div>
                  {ignoredRow && <span className="tag">已忽略</span>}
                  <ResultBadge status={job.status} label={job.status_label} />
                </div>;
              })}
              {!(issuesOnly ? jobIssues : jobs).length && <p className="cloud-center-empty">暂无符合条件的云端作业。</p>}
            </div>
          )}
          {dashboard?.is_admin && !dashboard.admin_api && (
            <div className="panel cloud-admin-note">
              <ShieldCheck size={16} aria-hidden="true" />
              <span>当前云端版本尚未提供桌面管理接口，邀请、租户和服务器运维请前往网页控制台。</span>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void openWebConsole()}>
                打开网页控制台
              </button>
            </div>
          )}
          </div>
        </>
      )}
    </section>
  );
}
