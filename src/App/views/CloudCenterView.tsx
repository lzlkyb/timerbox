import { useEffect, useRef, useState } from "react";
import "./secondary.css";
import { openUrl } from "@tauri-apps/plugin-opener";
import { cloudLabel, cloudProgress, nextCloudTime, snapshots, taskKey, type CloudTask } from "../../planState";
import { triggerLabel } from "../../api/labels";
import { api, type AppCloudDashboard } from "../../api";
import { ChevronRight, Cloud, Monitor, CircleAlert, RefreshCw, ShieldCheck, LogOut } from "lucide-react";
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

type Section = "overview" | "tasks" | "devices" | "runs" | "jobs" | "admin";

const SECTIONS: { id: Section; label: string }[] = [
  { id: "overview", label: "概览" },
  { id: "tasks", label: "同步任务" },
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
  cloud: CloudCtl;
  onViewCloudTasks?: () => void;
  /** 云端登录/注册结果的全局提示（成功/失败） */
  onNotify?: (msg: string, tone?: "info" | "error") => void;
  /** 递增信号：顶栏「云端」入口要求回到概览并定位会员摘要卡 */
  focusSignal?: number;
  adminFocus?: number;
  onAdminChange?: (selected: boolean) => void;
  /** 打开本机统一执行日志；由父组件接线后，云端记录也能回到同一查看入口 */
  onOpenLogs?: (run?: AppCloudDashboard["runs"][number]) => void;
  /** 打开会员中心弹框：会员操作（套餐、订单、推荐、通知、兑换、续费）统一在弹框里完成 */
  onOpenMembership: (target: MembershipOpenTarget) => void;
}

export default function CloudCenterView({ active, cloud, onViewCloudTasks, onNotify, focusSignal = 0, adminFocus = 0, onAdminChange, onOpenLogs, onOpenMembership }: Props) {
  const state = cloud.cloud;
  const dashboard = state?.account_email && cloud.dashboard?.email !== state.account_email ? null : cloud.dashboard;
  const adminReady = dashboard?.is_admin === true && dashboard.admin_api === true;
  const sections = adminReady ? [...SECTIONS, { id: "admin" as const, label: "管理" }] : SECTIONS;
  const [deviceId, setDeviceId] = useState<number | null>(null);
  const [issuesOnly, setIssuesOnly] = useState(false);
  const [section, setSection] = useState<Section>("overview");
  // 账号或权限变化后「管理」分区可能消失：停留在旧分区会显示空白，回退到概览
  const current: Section = sections.some((item) => item.id === section) ? section : "overview";
  useEffect(() => { onAdminChange?.(current === "admin"); }, [current, onAdminChange]);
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

  // 从顶栏点「云端」进来：用户上次可能停在执行记录、云端作业或管理，会员摘要卡不在眼前；
  // 这里统一回到概览，摘要卡渲染出来后由 MembershipSummary 负责滚到可见处并聚焦
  useEffect(() => {
    if (!focusSignal) return;
    setSection("overview");
  }, [focusSignal]);

  useEffect(() => {
    if (adminFocus) setSection("admin");
  }, [adminFocus]);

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

  function openWebConsole() {
    const origin = (state?.origin || state?.default_origin || "").replace(/\/+$/, "");
    if (!origin) {
      setError("尚未配置云端地址，无法打开网页控制台");
      return;
    }
    void openUrl(origin + "/admin").catch((e) => setError(String(e)));
  }

  async function signOut() {
    if (!window.confirm("退出后，已托管任务仍由云端执行。本机任务不受影响。确认退出吗？")) return;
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
  const hosted = dashboard?.tasks.filter(t => t.executor === "cloud" && t.enabled) ?? [];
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

  function recordTitle(row: { device_id?: number | null; task_local_id: string }) {
    // 旧记录无法区分两台设备的同名任务，不提供可能指错的跳转。
    const id = row.device_id;
    const task = id == null ? null : byTask.get(taskKey(id, row.task_local_id))?.task;
    return <div>{task ? taskTitle(task) : <strong>{row.task_local_id}</strong>}
      <small> · {id == null ? "来源设备未知" : devices.get(id) ?? task?.device_name ?? "设备 " + id}</small>
    </div>;
  }

  const issueToggle = <button className="btn btn-ghost btn-sm" aria-pressed={issuesOnly} onClick={() => setIssuesOnly(!issuesOnly)}>
    {issuesOnly ? "查看全部" : "只看异常"}
  </button>;

  return (
    <section className="secondary" id="view-cloud" hidden={!active} aria-labelledby="cloud-center-heading">
      <div className="page-head cloud-center-head">
        <div>
          <h1 className="workspace-title" id="cloud-center-heading">云端中心</h1>
          <p>{accountReady ? "退出账号后，已托管任务继续执行。" : "本地任务始终可用。登录后可查看云端任务和设备。"}</p>
        </div>
        {accountReady && (
          <div className="cloud-center-actions">
            {state?.paired && <button className="btn btn-ghost btn-sm" title="把本机任务计划同步到云端" onClick={cloud.sync} disabled={cloud.busy || loading}>同步任务计划</button>}
            <button className="btn btn-ghost btn-sm" title="重新读取云端状态、任务和记录" onClick={() => void refresh()} disabled={loading}>
              <RefreshCw size={14} aria-hidden="true" />{loading ? "刷新云端中…" : "刷新云端"}
            </button>
            <button className="btn btn-ghost btn-sm" onClick={() => void signOut()} disabled={cloud.busy}>
              <LogOut size={14} aria-hidden="true" />退出账号
            </button>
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
          {cloud.msg && <p className={"cloud-msg cloud-msg-" + cloud.msg.kind} role="status">{cloud.msg.text}</p>}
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
              {visibleTotal === 0 && !dashboard.membership && <p className="hint">近期异常：暂无</p>}
              {visibleTotal > 0 && <div className="workspace-issue issue-board" role="group" aria-label="近期异常">
                <div className="issue-board-head">
                  <CircleAlert size={18} aria-hidden="true" />
                  <strong>近期异常 {visibleTotal} 条</strong>
                  <small>仅显示最近 72 小时内、且之后没有成功记录的异常</small>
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
                {visibleRuns.slice(0, 3).map(run => <div className="issue-row" key={run.id} data-issue-kind="run" data-issue-id={run.id}>
                  <CircleAlert size={16} aria-hidden="true" />
                  <div><b>{run.account || run.task_local_id} · {run.detail || run.outcome_label || cloudLabel(run.outcome)}</b>
                    <small>{time(run.created_at)} · {run.outcome_label || cloudLabel(run.outcome)}</small></div>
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
              <div className="panel workspace-devices">
                <button title={"共同步 " + dashboard.tasks.length + " 项"} onClick={onViewCloudTasks ?? (() => selectSection("tasks"))}><Cloud size={18} />查看云端计划<b>已启用 {hosted.length} 项</b><ChevronRight size={16} /></button>
                {!dashboard.membership && quota && <button onClick={() => selectSection("jobs")}>今日云端用量<b>{quota.used} / {quota.limit} · {quota.timezone}{quota.reset_at && " · " + time(quota.reset_at) + " 重置"}</b></button>}
                {dashboard.devices.map(device => <button key={device.id} onClick={() => selectSection("devices")}>
                  <Monitor size={18} />{device.name}<b>上次在线　{time(device.last_seen_at)}</b><ChevronRight size={16} />
                </button>)}
              </div>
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
                    <small>{task.device_name ?? "未知设备"} · {task.enabled ? "已启用" : "已暂停"}{task.device_id !== state.device_id && " · 由来源设备管理"}</small>
                    {task.enabled && task.executor === "cloud" && <small>下次执行 {stale ? "待同步" : nextCloudTime(task.next_run_at)}
                      {task.schedule?.times?.length ? " · 计划 " + task.schedule.times.join("、") + " " + (task.timezone ?? "") : ""}</small>}
                    {progress.label && <small className={progress.attention ? "is-error" : ""}>{progress.label} · {time(progress.at)} {progress.retry}</small>}
                  </div>
                  <span className={"tag " + (task.executor === "cloud" ? "tag-cloud" : "")}>{task.executor === "cloud" ? "云端执行" : "本机任务镜像"}</span>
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
              <p className="cloud-center-hint">查看任务结果、触发方式和账号摘要。需要排查排队、重试或调度时，请打开调度诊断。</p>
              {onOpenLogs && <button className="btn btn-ghost btn-sm" onClick={() => onOpenLogs()}>打开统一日志</button>}
              {(issuesOnly ? runIssues : runs).map(run => {
                const ignoredRow = isIgnored(ignored, "run", run.id) || run.acked_at != null;
                return <div className="cloud-list-row" key={run.id} data-issue-kind="run" data-issue-id={run.id} data-ignored={ignoredRow ? "true" : undefined}>
                  <div>{recordTitle(run)}<small>{time(run.created_at)} · {run.trigger_label ?? triggerLabel(run.trigger)}{run.account && " · " + run.account}{run.detail && " · " + run.detail}</small></div>
                  {ignoredRow && <span className="tag">已忽略</span>}
                  <ResultBadge status={run.outcome} label={run.outcome_label} />
                  {onOpenLogs && <button className="btn btn-ghost btn-sm" onClick={() => onOpenLogs(run)}>在统一日志中查找</button>}
                </div>;
              })}
              {!(issuesOnly ? runIssues : runs).length && <p className="cloud-center-empty">暂无符合条件的执行记录。</p>}
            </div>
          )}
          {dashboard && current === "jobs" && (
            <div className="panel cloud-list">
              <h2>云端作业 <span className="tag">高级诊断</span> {issueToggle}</h2>
              <p className="cloud-center-hint">用于排查队列、重试、调度和作业状态；日常查看结果请使用执行记录或统一日志。</p>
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
          {dashboard && adminReady && current === "admin" && <CloudAdminView onSessionExpired={cloud.reload} />}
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
