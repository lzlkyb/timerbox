import { useEffect, useRef, useState } from "react";
import { RefreshCw, ShieldCheck, LogOut } from "lucide-react";
import CloudAccess from "./CloudAccess";
import CloudInsecureNotice from "../CloudInsecureNotice";
import type { CloudCtl } from "../useCloud";

type Section = "overview" | "tasks" | "devices" | "runs" | "jobs";

const SECTIONS: { id: Section; label: string }[] = [
  { id: "overview", label: "概览" },
  { id: "tasks", label: "任务" },
  { id: "devices", label: "设备" },
  { id: "runs", label: "执行记录" },
  { id: "jobs", label: "云端作业" },
];

function time(ts: number | null | undefined) {
  return ts ? new Date(ts * 1000).toLocaleString() : "从未连接";
}

function labelStatus(status: string) {
  return ({
    queued: "已排队",
    running: "执行中",
    done: "已完成",
    failed: "失败",
    needs_auth: "需要重新授权",
    uncertain: "结果待核实",
    checked: "成功",
    checked_in: "成功",
  } as Record<string, string>)[status] ?? status;
}

interface Props {
  active: boolean;
  cloud: CloudCtl;
}

export default function CloudCenterView({ active, cloud }: Props) {
  const dashboard = cloud.dashboard;
  const [section, setSection] = useState<Section>("overview");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [needsLogin, setNeedsLogin] = useState(false);
  const panelRef = useRef<HTMLDivElement>(null);

  function selectSection(next: Section) {
    setSection(next);
    // 切换分区后主滚动区回到顶部，新内容从头看
    const scroller = panelRef.current?.closest<HTMLElement>(".app-main");
    if (scroller) scroller.scrollTop = 0;
    document.getElementById(`cloud-tab-${next}`)?.focus();
  }

  function onNavKey(event: React.KeyboardEvent<HTMLElement>) {
    const index = SECTIONS.findIndex((item) => item.id === section);
    let next = index;
    if (event.key === "ArrowRight") next = (index + 1) % SECTIONS.length;
    else if (event.key === "ArrowLeft") next = (index - 1 + SECTIONS.length) % SECTIONS.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = SECTIONS.length - 1;
    else return;
    event.preventDefault();
    selectSection(SECTIONS[next].id);
  }

  async function refresh() {
    if (!cloud.cloud?.logged_in) return;
    setLoading(true);
    setError("");
    try {
      await cloud.refreshDashboard();
      setNeedsLogin(false);
    } catch (e) {
      const message = String(e);
      setError(message);
      if (/登录|会话|401/i.test(message)) setNeedsLogin(true);
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    if (active && cloud.cloud?.logged_in) void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, cloud.cloud?.logged_in, cloud.cloud?.last_sync]);

  async function signOut() {
    try {
      await cloud.logout();
      setNeedsLogin(false);
    } catch (e) {
      setError(String(e));
    }
  }

  const accountReady = cloud.cloud?.logged_in && !needsLogin;
  const showLogin = !accountReady;

  return (
    <section id="view-cloud" hidden={!active} aria-labelledby="cloud-center-heading">
      <div className="page-head cloud-center-head">
        <div>
          <h1 id="cloud-center-heading">云端中心</h1>
          <p>本地任务始终可用。登录只用于查看和管理云端功能。</p>
        </div>
        {accountReady && (
          <div className="cloud-center-actions">
            <button className="btn btn-ghost btn-sm" onClick={() => void refresh()} disabled={loading}>
              <RefreshCw size={14} aria-hidden="true" />{loading ? "刷新中…" : "刷新"}
            </button>
            <button className="btn btn-ghost btn-sm" onClick={() => void signOut()} disabled={cloud.busy}>
              <LogOut size={14} aria-hidden="true" />退出账号
            </button>
          </div>
        )}
      </div>

      {showLogin || !cloud.cloud?.paired ? (
        active && <CloudAccess cloud={cloud} expired={needsLogin} onConnected={() => {
          setNeedsLogin(false);
          setError("");
          if (needsLogin) void refresh();
        }} />
      ) : (
        <>
          <div className="panel cloud-account-strip">
            <div><span className="cloud-online-dot" />{dashboard?.email ?? cloud.cloud?.account_email}</div>
            <span>{cloud.cloud?.device_name || "此设备"} · 云端已连接</span>
            {dashboard?.is_admin && <span className="tag">管理员</span>}
          </div>
          {cloud.cloud?.insecure && <CloudInsecureNotice />}
          <nav className="cloud-section-nav" role="tablist" aria-label="云端中心分区" onKeyDown={onNavKey}>
            {SECTIONS.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                id={`cloud-tab-${item.id}`}
                aria-selected={section === item.id}
                aria-controls={`cloud-panel-${item.id}`}
                tabIndex={section === item.id ? 0 : -1}
                onClick={() => selectSection(item.id)}
              >
                {item.label}
              </button>
            ))}
          </nav>
          <div
            className="cloud-tab-panel"
            id={`cloud-panel-${section}`}
            role="tabpanel"
            aria-labelledby={`cloud-tab-${section}`}
            ref={panelRef}
            tabIndex={0}
          >
          {error && <p className="cloud-error" role="alert">{error}</p>}
          {loading && !dashboard ? <div className="panel cloud-center-empty">正在读取云端信息…</div> : null}
          {dashboard && section === "overview" && (
            <div className="cloud-stat-grid">
              <div className="panel cloud-stat"><span>任务</span><strong>{dashboard.tasks.length}</strong><small>来自已连接的设备</small></div>
              <div className="panel cloud-stat"><span>设备</span><strong>{dashboard.devices.length}</strong><small>最近心跳在线会显示为已连接</small></div>
              <div className="panel cloud-stat"><span>云端作业</span><strong>{dashboard.jobs.length}</strong><small>包含排队、执行与历史结果</small></div>
            </div>
          )}
          {dashboard && section === "tasks" && (
            <div className="panel cloud-list">
              <h2>云端任务</h2>
              {dashboard.tasks.length === 0 ? <p className="cloud-center-empty">尚无同步任务。可在任务卡上选择云端执行。</p> : dashboard.tasks.map((task) => (
                <div className="cloud-list-row" key={String(task.device_id) + "-" + task.local_id}>
                  <div><strong>{task.name}</strong><small>{task.device_name ?? "未知设备"} · {task.enabled ? "已启用" : "已暂停"}</small></div>
                  <span className={"tag " + (task.executor === "cloud" ? "tag-cloud" : "")}>{task.executor === "cloud" ? "云端执行" : "本机任务镜像"}</span>
                </div>
              ))}
            </div>
          )}
          {dashboard && section === "devices" && (
            <div className="panel cloud-list">
              <h2>已连接设备</h2>
              {dashboard.devices.map((device) => {
                const online = device.last_seen_at != null && Date.now() / 1000 - device.last_seen_at < 120;
                return <div className="cloud-list-row" key={device.id}><div><strong>{device.name}</strong><small>添加于 {time(device.created_at)} · 最近活动 {time(device.last_seen_at)}</small></div><span className={"tag " + (online ? "tag-online" : "")}>{online ? "在线" : "离线"}</span></div>;
              })}
              {dashboard.devices.length === 0 && <p className="cloud-center-empty">尚无连接设备。</p>}
            </div>
          )}
          {dashboard && section === "runs" && (
            <div className="panel cloud-list">
              <h2>最近执行记录</h2>
              {dashboard.runs.map((run) => <div className="cloud-list-row" key={run.id}><div><strong>{run.task_local_id}</strong><small>{time(run.created_at)} · {run.trigger}{run.detail ? " · " + run.detail : ""}</small></div><span className="tag">{labelStatus(run.outcome)}</span></div>)}
              {dashboard.runs.length === 0 && <p className="cloud-center-empty">还没有执行记录。</p>}
            </div>
          )}
          {dashboard && section === "jobs" && (
            <div className="panel cloud-list">
              <h2>云端作业</h2>
              {dashboard.jobs.map((job) => <div className="cloud-list-row" key={job.id}><div><strong>{job.task_local_id}</strong><small>{job.business_day} · {time(job.updated_at)}{job.detail ? " · " + job.detail : ""}</small></div><span className="tag">{labelStatus(job.status)}</span></div>)}
              {dashboard.jobs.length === 0 && <p className="cloud-center-empty">还没有云端作业。</p>}
            </div>
          )}
          {dashboard?.is_admin && <div className="panel cloud-admin-note"><ShieldCheck size={16} aria-hidden="true" /><span>管理员账号已识别。邀请、租户和服务器运维管理仍在现有网页控制台中。</span></div>}
          </div>
        </>
      )}
    </section>
  );
}
