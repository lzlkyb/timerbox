import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CircleAlert, Clock3, FileText, Cloud } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { api, type DailySite } from "./api";
import type { AgentPage, PetState } from "./api/agent";
import AgentPanel from "./agent/AgentPanel";
import PetStageLive from "./agent/PetStageLive";
import { createAgentRuntime } from "./agent/runtime";
import { approachPet, dispatch as petEvent, resetPet } from "./agent/petStore";
import UpdatePanel from "./UpdatePanel";
import UpgradeWelcomeBar from "./update/UpgradeWelcomeBar";
import pkg from "../package.json";
import { markSeen, unreadCount } from "./changelog";
import { MODE_HINT, MODE_LABEL, THEME_MODES, useTheme } from "./theme";
import { useUpdate } from "./useUpdate";
import { THEME_ICONS, VIEWS, type NewCheckin, type View } from "./App/meta";
import { useAccountsSection } from "./App/useAccountsSection";
import { useAppData } from "./App/useAppData";
import { useCloud } from "./App/useCloud";
import { useEvents } from "./App/useEvents";
import { useSiteActions } from "./App/useSiteActions";
import { triggerMessage, useTaskActions } from "./App/useTaskActions";
import { useTitlebarDrag } from "./App/useTitlebarDrag";
import { useToast, type Notify } from "./App/useToast";
import WindowControls from "./App/WindowControls";
import AccountsView from "./App/views/AccountsView";
import LogsView from "./App/views/LogsView";
import PlanView from "./App/views/PlanView";
import SettingsView from "./App/views/SettingsView";
import CloudCenterView from "./App/views/CloudCenterView";
import MembershipUpgradeDialog from "./App/views/MembershipUpgradeDialog";
import type { MembershipOpenTarget, MembershipTab } from "./App/views/membershipModel";
import { CloudTierBadge } from "./App/views/TierBadge";
import { expiryReminder, membershipBadge } from "./App/views/membershipModel";
import type { TaskCreatePreset } from "./App/views/TaskCreateModal";
import "./App.css";

export default function App() {
  const { toast, notify: rawNotify } = useToast();
  // 失败提示同时告诉玥玥：让她做出关心的反应，而不是只弹一条提示
  const notify = useCallback<Notify>((msg, tone) => {
    rawNotify(msg, tone);
    if (tone === "error") petEvent({ type: "result", ok: false, now: Date.now() });
  }, [rawNotify]);
  // 后端那几份数据 + 事件订阅：跑没跑完、绑定成没成，都以后端为准
  const data = useAppData(notify);
  const cloud = useCloud();
  useEvents(notify, data, cloud.reload);
  const lastDashboardError = useRef("");
  useEffect(() => {
    const previous = lastDashboardError.current;
    const current = cloud.dashboardError ?? "";
    lastDashboardError.current = current;
    if (!cloud.cloud?.logged_in || current === previous) return;
    const category = current ? "控制台刷新失败" : "控制台连接恢复";
    const detail = current || "云端控制台已恢复正常";
    void api.logCloudSystemEvent(category, detail).then(() => data.refreshLogs()).catch(() => {});
  }, [cloud.cloud?.logged_in, cloud.dashboardError, data.refreshLogs]);

  const [focusTask, setFocusTask] = useState<{ id?: string; cloud?: boolean } | null>(null);
  // 从任务卡超额引导跳到云端中心时记下原任务：付款/兑换到账后回到它继续操作
  const [returnTask, setReturnTask] = useState<{ id: string; name: string } | null>(null);
  // 会员中心弹框（唯一会员操作界面）：任务卡超额引导带原任务（到账后回到它），新建任务里的入口不带；
  // 点顶栏档位徽章直接开会员卡概览（tab = overview），其余入口默认落在套餐比较；
  // dialog 让概览里的「兑换会员码 / 通知记录」直达对应内部弹窗，renew 用于到期条一键续费
  const [upgrade, setUpgrade] = useState<{
    task?: { id: string; name: string };
    tab?: MembershipTab;
    dialog?: "redeem" | "notices";
    renew?: boolean;
  } | null>(null);
  // 递增一次 = 顶栏「云端」入口要求云端中心回到概览并定位到会员卡
  const [cloudFocus, setCloudFocus] = useState(0);
  const [focusRun, setFocusRun] = useState<{ id: string } | null>(null);
  const [focusLogQuery, setFocusLogQuery] = useState<string | null>(null);
  const [focusConnectionId, setFocusConnectionId] = useState<string | null>(null);
  function viewTask(id: string) { navigate("plan"); setFocusTask({ id }); }
  const [view, setView] = useState<View | "cloud">("plan");
  // 有没看过的更新说明时，在「设置」上挂一个点；点进去即标记已读
  const [unread, setUnread] = useState(() => unreadCount());
  // 递增一次 = 请设置页展开并滚到更新历史（独立信号，不复用已读状态）
  const [aboutFocus, setAboutFocus] = useState(0);
  // 递增一次 = 请设置页滚到「AI 管家」分区（会话面板里的「模型设置」）
  const [aiFocus, setAiFocus] = useState(0);
  // 盒仔玥玥的会话面板与角色状态
  const [agentOpen, setAgentOpen] = useState(false);
  // 计划页里需要用户处理的事项：角色旁的气泡据此提醒，不自动打开对话
  const [planPending, setPlanPending] = useState<string[]>([]);
  const reportPlanPending = useCallback((items: string[]) => {
    setPlanPending(prev => (prev.length === items.length && prev.every((item, index) => item === items[index]) ? prev : items));
  }, []);
  // 这一份会话由什么在回答：模型服务（附模型名）还是本地规则
  const [agentSource, setAgentSource] = useState<"model" | "local">("local");
  const [agentModel, setAgentModel] = useState<string | undefined>(undefined);
  const [showAddTask, setShowAddTask] = useState(false);
  const [taskPreset, setTaskPreset] = useState<TaskCreatePreset | null>(null);
  const [newCheckin, setNewCheckin] = useState<NewCheckin | null>(null);
  const main = useRef<HTMLElement>(null);
  const checkinForm = useRef<HTMLFormElement>(null);
  // 运行时只建一次：它只是把调用转给 Tauri 命令，不保存状态
  const runtime = useMemo(() => createAgentRuntime(), []);
  const agentTimer = useRef<number | undefined>(undefined);

  const tasks = useTaskActions({
    cfg: data.cfg,
    setCfg: data.setCfg,
    unsaved: data.unsaved,
    notify,
    loadAll: data.loadAll,
    refreshStatus: data.refreshStatus,
    running: data.running,
    setPendingRun: data.setPendingRun,
  });
  const site = useSiteActions({
    cfg: data.cfg,
    status: data.status,
    templates: data.templates,
    setTemplates: data.setTemplates,
    newCheckin,
    setNewCheckin,
    setShowAddTask,
    notify,
    loadAll: data.loadAll,
    refreshStatus: data.refreshStatus,
    checkinForm,
  });
  const accounts = useAccountsSection({
    cfg: data.cfg,
    setCfg: data.setCfg,
    unsaved: data.unsaved,
    notify,
    loadAll: data.loadAll,
  });

  // 更新状态机。传入 notify 以便失败时复用同一个 toast 通道
  const update = useUpdate(notify);
  // 界面主题：自动 / 浅色 / 深色，选择存 localStorage，首帧由 theme-boot.js 应用
  const { mode, setMode } = useTheme();
  // 无边框窗口的顶栏自己接管拖拽（内置 drag region 会在激活那一下就把窗口拖走）
  const onTitlebarDrag = useTitlebarDrag();

  function navigate(next: View | "cloud") {
    if (view === next) return;
    if (next !== "cloud") setReturnTask(null);
    if (main.current) main.current.scrollTop = 0;
    setView(next);
    // 有没看过的说明时直接把它摆到眼前，比弹一个会被忽略的 toast 有用
    if (next === "settings" && unread > 0) {
      setAboutFocus((value) => value + 1);
      markSeen();
      setUnread(0);
    }
  }

  /**
   * 升级欢迎条上的「查看更新内容」。
   *
   * 不复用 `navigate`：它在 `view === next` 时早退，而升级后用户很可能本来就停在
   * 设置页 —— 那样点了会毫无反应。这里直接用递增信号驱动展开。
   */
  function openHistory() {
    if (main.current) main.current.scrollTop = 0;
    setView("settings");
    setAboutFocus((value) => value + 1);
    // 用户正在看历史，等同于已读
    markSeen();
    setUnread(0);
  }

  /** 从会话面板跳到设置页的「AI 管家」：复用设置页，但不顺手展开更新历史 */
  function openAgentSettings() {
    if (main.current) main.current.scrollTop = 0;
    setReturnTask(null);
    setView("settings");
    setAiFocus((value) => value + 1);
    if (unread > 0) {
      markSeen();
      setUnread(0);
    }
  }

  /**
   * 打开玥玥的会话面板：先让角色招一下手，抬手那一帧出现后再把面板滑进来。
   * 顺手读一次 AI 设置，面板副标题才能如实写「模型服务 · xxx」还是「本地规则」。
   */
  function openAgent() {
    petEvent({ type: "greet", greeting: "greet", now: Date.now() });
    window.clearTimeout(agentTimer.current);
    agentTimer.current = window.setTimeout(() => setAgentOpen(true), 420);
    api.agentGetSettings().then((settings) => {
      setAgentSource(settings.mode === "model" ? "model" : "local");
      setAgentModel(settings.mode === "model"
        ? (settings.source === "cloud" ? settings.cloud?.model : settings.model) || undefined
        : undefined);
    }, () => {
      setAgentSource("local");
      setAgentModel(undefined);
    });
  }

  /** 关面板：先松开对话里的状态、告诉状态机面板关了，告别动作才排得进来 */
  function closeAgent() {
    (["listening", "thinking", "speaking", "executing"] as PetState[]).forEach((state) => {
      petEvent({ type: "leave", state, now: Date.now() });
    });
    petEvent({ type: "panel", open: false, now: Date.now() });
    petEvent({ type: "greet", greeting: "bye", now: Date.now() });
    setAgentOpen(false);
  }

  // 每次进入应用都从干净的玥玥状态开始（上一个窗口卸载后状态机还在模块里）
  useEffect(() => {
    resetPet();
    return () => window.clearTimeout(agentTimer.current);
  }, []);
  // 首页只有一个定时器，在 petStore 里；这里只把用户活动告诉状态机
  useEffect(() => {
    const wake = () => petEvent({ type: "activity", now: Date.now() });
    window.addEventListener("pointerdown", wake);
    window.addEventListener("keydown", wake);
    return () => {
      window.removeEventListener("pointerdown", wake);
      window.removeEventListener("keydown", wake);
    };
  }, []);
  useEffect(() => {
    petEvent({ type: "panel", open: agentOpen, now: Date.now() });
  }, [agentOpen]);

  const doClearLogs = useCallback(async () => {
    try {
      await api.clearLogs();
      await data.refreshLogs();
      // 后端已把 last 置空，状态条必须一起刷新，否则仍显示上一轮结果
      await data.refreshStatus();
      notify("日志已清空");
    } catch (e) {
      notify(`清空失败: ${e}`, "error");
    }
  }, [data.refreshLogs, data.refreshStatus, notify]);

  const cfg = data.cfg;
  const enabledAccounts = cfg.accounts.filter((a) => a.enabled).length;
  const enabledTasks = cfg.tasks.filter((t) => t.enabled && t.schedule.times.length > 0);
  const boundSites = cfg.site_connections.filter((c) => c.auth_state === "ok").length;
  // 会话面板带入哪一段上下文：云端中心也算一个页面
  const agentPage: AgentPage =
    view === "accounts" || view === "logs" || view === "settings" || view === "cloud" ? view : "plan";
  const greet = () => approachPet();
  // 这次启动读配置时出的状况：读不出来时界面上的账号和任务只是个替身，必须说清楚
  const configNotes = data.status?.config_notes ?? [];
  const unverified = data.status?.unverified ?? [];
  const petPending = view === "plan"
    ? [...planPending, ...unverified.map(day => `${day.site} 有一次签到待核对`)]
    : [];
  // 顶栏云端入口的档位徽章：只看 dashboard 内嵌的会员状态（旧服务端缺字段 / 未登录 → null，不额外请求）
  const tierBadge = membershipBadge(cloud.dashboard?.membership);

  // 点顶栏「云端」：进云端中心并回到概览、定位会员摘要卡（用户可能上次停在执行记录等分区）
  function openCloud() {
    navigate("cloud");
    setCloudFocus((value) => value + 1);
  }

  // 云端中心会员摘要卡的入口：统一打开会员中心弹框并落到对应位置
  function openMembership(target: MembershipOpenTarget) {
    const task = returnTask ?? undefined;
    if (target === "redeem" || target === "notices") {
      setUpgrade({ tab: "overview", dialog: target, task });
      return;
    }
    if (target === "renew") {
      setUpgrade({ tab: "overview", renew: true, task });
      return;
    }
    setUpgrade({ tab: target, task });
  }

  // 会员到期前 3 天发一次系统通知（按账号 + 到期时间去重，本地记录已提醒过的时间戳）
  const expiryNoticeSent = useRef("");
  const expiryMembership = cloud.dashboard?.membership ?? null;
  const expiryEmail = cloud.dashboard?.email ?? cloud.cloud?.account_email ?? "";
  useEffect(() => {
    if (!expiryMembership) return;
    const reminder = expiryReminder(expiryMembership);
    if (!reminder) return;
    const key = `timerbox.expiryNotice.${expiryEmail}`;
    const seenKey = `${key}|${reminder.stamp}`;
    if (expiryNoticeSent.current === seenKey) return;
    try {
      if (localStorage.getItem(key) === reminder.stamp) {
        expiryNoticeSent.current = seenKey;
        return;
      }
      localStorage.setItem(key, reminder.stamp);
    } catch {
      // 本地存储不可用时只按内存去重，本次会话仍只提醒一次
    }
    expiryNoticeSent.current = seenKey;
    void invoke("plugin:notification|notify", {
      options: { title: reminder.title, body: reminder.body },
    }).catch(() => {
      // 系统关掉通知权限时不影响主流程
    });
  }, [expiryMembership, expiryEmail]);

  return (
    <div className="app">
      {/* 无边框窗口：这一行同时是标题栏。data-tauri-drag-region="false" 关掉
          内置脚本，拖拽与双击最大化由 useTitlebarDrag 接管。 */}
      <header
        className="topbar"
        data-tauri-drag-region="false"
        onMouseDown={onTitlebarDrag}
      >
        <div className="topbar-inner shell-width">
          <div className="brand">
            <img className="brand-mark" src={`${import.meta.env.BASE_URL}timerbox.svg`} alt="" />
            <span>TimerBox</span>
          </div>
          <nav className="workspace-nav" aria-label="工作区">
            {VIEWS.map(({ id, label, icon: Icon }) => (
              <button
                key={id}
                type="button"
                aria-current={view === id ? "page" : undefined}
                aria-controls={`view-${id}`}
                onClick={() => navigate(id)}
              >
                <Icon size={16} aria-hidden="true" />
                {label}
                {id === "settings" && unread > 0 ? (
                  <span
                    className="nav-dot"
                    title={`${unread} 项更新说明`}
                    aria-label={`${unread} 项更新说明`}
                  />
                ) : null}
              </button>
            ))}
          </nav>
          {planPending.length > 0 && <button type="button" className="btn btn-ghost btn-sm pending-entry" onClick={() => navigate("plan")} title={planPending.slice(0, 3).join("；")}><CircleAlert size={15} aria-hidden="true" />待处理 {planPending.length}</button>}
          <div className="topbar-right">
            <button
              type="button"
              className="btn btn-ghost btn-sm cloud-entry"
              aria-current={view === "cloud" ? "page" : undefined}
              aria-controls="view-cloud"
              title={tierBadge?.title ?? "云端"}
              aria-label={tierBadge ? `云端，${tierBadge.title}` : undefined}
              onClick={openCloud}
            >
              <Cloud size={15} aria-hidden="true" />
              <span className="cloud-entry-label">云端</span>
              {tierBadge ? <span className="cloud-entry-short">{tierBadge.label}</span> : null}
              {cloud.dashboard && (cloud.dashboard.unread_notices ?? 0) > 0 ? (
                <span
                  className="membership-unread"
                  aria-label={`${cloud.dashboard.unread_notices} 条未读通知`}
                  title={`${cloud.dashboard.unread_notices} 条未读通知`}
                >
                  {(cloud.dashboard.unread_notices ?? 0) > 99 ? "99+" : cloud.dashboard.unread_notices}
                </span>
              ) : null}
            </button>
            {tierBadge ? (
              <button
                type="button"
                className="btn btn-ghost btn-sm cloud-tier-entry"
                title={tierBadge.title}
                aria-label={`会员中心：${tierBadge.title}`}
                onClick={() => setUpgrade({ tab: "overview" })}
              >
                <CloudTierBadge badge={tierBadge} />
              </button>
            ) : null}
            <div className="theme-switch" role="group" aria-label="界面主题">
              {THEME_MODES.map((m) => {
                const Icon = THEME_ICONS[m];
                return (
                  <button
                    key={m}
                    type="button"
                    aria-pressed={mode === m}
                    title={MODE_HINT[m]}
                    onClick={() => setMode(m)}
                  >
                    <Icon size={14} aria-hidden="true" />
                    <span>{MODE_LABEL[m]}</span>
                  </button>
                );
              })}
            </div>
            <WindowControls />
          </div>
        </div>
      </header>

      <main className="app-main" ref={main}>
        <div className="shell-width workspace">
          {!data.ready ? (
            <div className="panel app-loading" role="status">
              <span className="spinner" aria-hidden="true" />
              <span>正在读取配置…</span>
            </div>
          ) : (
            <>
          {/* 读配置时出的状况放在所有页面之上：它影响的不只是某一页的保存 */}
          {configNotes.length > 0 && (
            <div className={data.status?.config_readonly ? "notice-banner notice-danger" : "notice-banner notice-warn"} role="alert">
              <CircleAlert size={16} aria-hidden="true" />
              <div className="notice-banner-text">
                <strong>
                  {data.status?.config_readonly
                    ? "配置文件读不出来，这次运行的修改不会保存"
                    : "读取配置时发现了问题，已经处理"}
                </strong>
                {configNotes.map((note) => (
                  <span key={note}>{note}</span>
                ))}
              </div>
            </div>
          )}

          {/* 提交后没拿到明确回执的签到：通知只弹一次，这里一直提醒到用户核对过 */}
          {unverified.length > 0 && (
            <div className="notice-banner notice-warn" role="alert">
              <CircleAlert size={16} aria-hidden="true" />
              <div className="notice-banner-text">
                <strong>有 {unverified.length} 次签到结果需要你去站点核对</strong>
                <span>那一次提交后没有拿到明确的回执，应用没有重复提交。请到站点上看一眼当天是否已签到。</span>
                <ul className="notice-list">
                  {unverified.map((day) => (
                    <li key={day.key}>
                      <span>
                        {day.site} · {day.business_day} · {day.trigger}
                        {day.account ? ` · ${day.account}` : ""}
                        {day.detail ? ` · ${day.detail}` : ""}
                      </span>
                      <button className="btn btn-ghost btn-sm" onClick={() => void site.acknowledge(day)}>
                        已核对
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            </div>
          )}

          <PlanView
            active={view === "plan"}
            tasks={cfg.tasks}
            focusTask={focusTask}
            accounts={cfg.accounts}
            handoffs={cfg.handoffs}
            connections={cfg.site_connections}
            status={data.status}
            last={data.last}
            logs={data.logs}
            onViewLog={(id) => {
              navigate("logs");
              setFocusRun({ id });
            }}
            running={data.running}
            runningTaskId={data.runningTaskId}
            templates={data.templates}
            onTemplates={data.setTemplates}
            showAddTask={showAddTask}
            onOpenAddTask={() => {
              setNewCheckin(null);
              setTaskPreset(null);
              setShowAddTask(true);
            }}
            onCloseAddTask={() => {
              // 关闭弹窗时一并丢掉选到一半的签到选项
              setNewCheckin(null);
              setTaskPreset(null);
              setShowAddTask(false);
            }}
            taskPreset={taskPreset}
            newCheckin={newCheckin}
            onNewCheckin={setNewCheckin}
            onAddTask={site.addTask}
            onReload={async () => {
              const refreshed = await data.refreshConfig();
              if (!refreshed) throw new Error("配置刷新失败，请稍后重试");
            }}
            onConfirmManual={async (id, day) => {
              await api.confirmManualCheckin(id, day);
              await data.refreshConfig();
            }}
            onCreateCheckin={site.createCheckin}
            checkinForm={checkinForm}
            onRunAll={tasks.doRunAll}
            onCancelBind={() => void site.cancelBind()}
            onCommit={tasks.commitCfg}
            onChangeSchedule={tasks.patchSchedule}
            onRun={async (task, force) => { await tasks.runTask(task, force); if (task.cloud) await cloud.refreshDashboard().catch(() => {}); }}
            onRemove={(task) => void tasks.removeTask(task)}
            onBind={site.bindFromTask}
            onUnbind={(task) => void site.unbindSite(task)}
            onSetCloud={async (task, enabled) => {
              if (enabled && cloud.cloud?.paired) {
                // 切云端前预检套餐名额：超限时不弹一句报错，而是抛出结构化错误让卡片给出引导
                const quota = await api.checkCloudQuota().catch(() => null);
                if (quota) {
                  const err = new Error(quota.error) as Error & { quota?: typeof quota };
                  err.quota = quota;
                  throw err;
                }
              }
              try {
                await tasks.setTaskCloud(task, enabled);
              } finally {
                // 云端手里的账号、以及上次上传失败的原因都可能变了：
                // 面板与任务卡上那两行提示要跟着变
                cloud.reload();
              }
            }}
            onViewCloud={(task) => {
              setReturnTask({ id: task.id, name: task.name });
              navigate("cloud");
            }}
            onUpgradeMember={(task) => setUpgrade({ task: task ? { id: task.id, name: task.name } : undefined })}
            upgrading={upgrade != null}
            cloud={cloud}
            confirmRemove={tasks.confirmRemove}
            confirmOrphan={site.confirmRemoveConnection}
            onCreateTaskFor={(c) => void site.createTaskFor(c)}
            onRemoveConnection={(c) => void site.removeConnection(c)}
            onNotify={notify}
            onPendingChange={reportPlanPending}
            pet={<PetStageLive view={view} pending={petPending} onGreet={greet} onOpen={openAgent} />}
            onRunRemote={(deviceId, id) => {
              return api.triggerRemoteCloudTask(deviceId, id)
                .then((result) => {
                  notify(triggerMessage(result.status));
                  return cloud.refreshDashboard().then(() => {}).catch(() => {});
                })
                .catch((e) => notify("云端任务执行失败: " + e, "error"));
            }}
          />

          <AccountsView
            active={view === "accounts"}
            accounts={cfg.accounts}
            logs={data.logs}
            dailyBindings={cfg.daily_bindings}
            onViewLog={id => { navigate("logs"); setFocusRun({ id }); }}
            connections={cfg.site_connections}
            templates={data.templates}
            tasks={cfg.tasks}
            onViewTask={viewTask}
            binding={data.status?.binding}
            onCancelBind={() => void site.cancelBind()}
            onBind={site.bindFromTask}
            onCreateTaskFor={c => void site.createTaskFor(c)}
            onRemoveConnection={c => void site.removeConnection(c)}
            confirmRemoveConnection={site.confirmRemoveConnection}
            focusConnectionId={focusConnectionId}
            showAdd={accounts.showAdd}
            onOpenAdd={() => accounts.setShowAdd(true)}
            onAddDaily={(dailySite: DailySite) => {
              accounts.closeAdd();
              setNewCheckin(null);
              setTaskPreset({ kind: "daily-checkin", dailySite });
              setShowAddTask(true);
            }}
            onAddWebsite={async () => {
              accounts.closeAdd();
              setShowAddTask(false);
              let templates = data.templates;
              if (!templates.length) {
                try {
                  templates = await api.listCheckinTemplates();
                  data.setTemplates(templates);
                } catch (error) {
                  notify("无法读取网站授权列表: " + error, "error");
                  return;
                }
              }
              const first = templates.find((template) => template.methods.length > 0);
              if (!first) {
                notify("当前没有可用的网站授权方式", "error");
                return;
              }
              setNewCheckin({ template: first.id, method: first.methods[0].id });
              setTaskPreset({ kind: "site-checkin" });
              setShowAddTask(true);
            }}
            onCloseAdd={accounts.closeAdd}
            draftUser={accounts.newUser}
            draftPassword={accounts.newPwd}
            onDraftUser={accounts.setNewUser}
            onDraftPassword={accounts.setNewPwd}
            onAdd={() => accounts.addAccount()}
            onSavePassword={(user, password) => accounts.savePassword(user, password)}
            onToggle={(user, enabled) => void accounts.toggleAccount(user, enabled)}
            onRemove={(user) => void accounts.removeAccount(user)}
            confirmRemove={accounts.confirmRemove}
          />

          <LogsView tasks={cfg.tasks} focusRun={focusRun} focusQuery={focusLogQuery} onViewTask={viewTask} active={view === "logs"} logs={data.logs} last={data.last} onClear={doClearLogs} />

          <SettingsView mode={mode} onModeChange={setMode} onOpenCloud={() => navigate("cloud")}
            active={view === "settings"}
            autostart={cfg.autostart}
            onAutostart={(v) => void tasks.toggleAutostart(v)}
            gapSeconds={cfg.sleep_gap_secs}
            onGapChange={tasks.changeGap}
            onGapBlur={tasks.commitCfg}
            cloud={cloud}
            aboutFocus={aboutFocus}
            aiFocus={aiFocus}
            update={update}
          />

          <CloudCenterView onViewCloudTasks={() => { navigate("plan"); setFocusTask({ cloud: true }); }}
            active={view === "cloud"}
            focusSignal={cloudFocus}
            cloud={cloud}
            onOpenLogs={(run) => { setFocusLogQuery(run?.task_local_id ?? null); navigate("logs"); }}
            onOpenMembership={openMembership}
            onNotify={notify}
          />
            </>
          )}
        </div>
      </main>

      <footer className="app-footer">
        <div className="footer-inner shell-width">
          <span className="footer-status">
            <Clock3 size={14} aria-hidden="true" />
            {data.ready
              ? `${enabledTasks.length} 项定时计划 · ${enabledAccounts} 个已启用账号${
                  boundSites > 0 ? ` · ${boundSites} 个站点账号` : ""
                }`
              : "正在读取配置…"}
          </span>
          <div className="footer-actions">
            <button
              className="footer-button"
              title="用记事本打开日志文件"
              onClick={() => api.openLogFile().catch((e) => notify(`打开日志失败: ${e}`, "error"))}
            >
              <FileText size={14} aria-hidden="true" />日志文件
            </button>
            <UpdatePanel update={update} />
          </div>
        </div>
      </footer>

      {/* 计划页的角色在概览卡右上；其它页面固定在右上角，随手能叫出玥玥 */}
      {data.ready && view !== "plan" && (
        <PetStageLive floating view={view} pending={petPending} onGreet={greet} onOpen={openAgent} />
      )}

      {upgrade && (
        <MembershipUpgradeDialog
          cloud={cloud}
          initialTab={upgrade.tab ?? "plans"}
          initialDialog={upgrade.dialog}
          autoRenew={upgrade.renew === true}
          returnTask={upgrade.task ?? null}
          onReturnTask={upgrade.task ? () => {
            const back = upgrade.task!;
            setUpgrade(null);
            setReturnTask(null);
            if (view !== "plan") navigate("plan");
            setFocusTask({ id: back.id });
            notify(`会员权益已到账，已回到「${back.name}」继续操作`);
          } : undefined}
          onClose={() => {
            setUpgrade(null);
            setReturnTask(null);
            // 弹框里可能刚付完款或改了订阅：关掉后让云端中心的会员摘要卡跟上
            void cloud.refreshDashboard().catch(() => {});
          }}
          onNotify={notify}
        />
      )}

      <AgentPanel
        open={agentOpen}
        page={agentPage}
        source={agentSource}
        modelName={agentModel}
        runtime={runtime}
        accounts={cfg.accounts}
        taskCount={cfg.tasks.length}
        enabledTaskCount={enabledTasks.length}
        accountCount={enabledAccounts}
        onClose={closeAgent}
        onOpenTask={(id) => { closeAgent(); if (id) viewTask(id); }}
        onOpenResult={(action) => {
          closeAgent();
          if (action.page === "plan" && action.id) viewTask(action.id);
          else if (action.page === "logs" && action.id) { setFocusRun({ id: action.id }); navigate("logs"); }
          else if (action.page === "accounts") {
            setFocusConnectionId(action.id ?? null);
            navigate("accounts");
          }
        }}
        onOpenLogs={() => { closeAgent(); navigate("logs"); }}
        onOpenSettings={() => { closeAgent(); openAgentSettings(); }}
        onRefresh={() => { void data.loadAll(); }}
        onNotify={notify}
      />

      {toast && (
        <div
          className={`toast${toast.tone === "error" ? " toast-error" : ""}${agentOpen ? " is-beside-agent" : ""}`}
          role={toast.tone === "error" ? "alert" : "status"}
        >
          {toast.text}
        </div>
      )}

      <UpgradeWelcomeBar currentVersion={pkg.version} onOpenHistory={openHistory} onRetry={update.check} />
    </div>
  );
}
