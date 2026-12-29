import { useSyncExternalStore, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CircleAlert, Cloud, PanelLeftClose, PanelLeftOpen, Settings2, Sun, Moon, ShieldCheck, UsersRound } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { api, type DailySite } from "./api";
import type { AgentPage, PetState } from "./api/agent";
import AgentPanel from "./agent/AgentPanel";
import { loadLocalPreferences, subscribeLocalAgentStorage } from "./agent/localPreferences";
import PetStageLive from "./agent/PetStageLive";
import { createAgentRuntime } from "./agent/runtime";
import { approachPet, dispatch as petEvent, resetPet, trackPetActivity } from "./agent/petStore";
import UpdatePanel from "./UpdatePanel";
import UpgradeWelcomeBar from "./update/UpgradeWelcomeBar";
import pkg from "../package.json";
import { markSeen, unreadCount } from "./changelog";
import { useTheme } from "./theme";
import { useUpdate } from "./useUpdate";
import { VIEWS, type NewCheckin, type View } from "./App/meta";
import { useAccountsSection } from "./App/useAccountsSection";
import { useAppData } from "./App/useAppData";
import { useCloud } from "./App/useCloud";
import { useCloudFeedback, useEvents } from "./App/useEvents";
import { useSiteActions } from "./App/useSiteActions";
import { triggerMessage, useTaskActions } from "./App/useTaskActions";
import { useTitlebarDrag } from "./App/useTitlebarDrag";
import { useToast, type Notify } from "./App/useToast";
import WindowControls from "./App/WindowControls";
import AccountsView from "./App/views/AccountsView";
import LogsView, { type LogTarget } from "./App/views/LogsView";
import { trialLabel } from "./App/views/TrialPanel";
import PlanView from "./App/views/PlanView";
import SettingsView from "./App/views/SettingsView";
import CloudCenterView from "./App/views/CloudCenterView";
import MembershipUpgradeDialog from "./App/views/MembershipUpgradeDialog";
import type { MembershipOpenTarget, MembershipTab, RenewalQuote } from "./App/views/membershipModel";
import { CloudTierBadge } from "./App/views/TierBadge";
import { expiryReminder, membershipBadge } from "./App/views/membershipModel";
import type { TaskCreatePreset } from "./App/views/TaskCreateModal";
import SettingsDirectory, { type SettingsCategory, type SettingsLocation } from "./App/SettingsDirectory";
import { petAvatar } from "./agent/petClips";
import { isMacRuntime } from "./App/macWindow";
import "./App.css";
import "./styles/shell.css";
import "./styles/workspace.css";
import { taskSaved } from "./TaskEditor/EditorYue";
import { PageCompanion } from "./agent/pageCompanion";
import "./agent/yue.css";
import "./styles/motion.css";
import { exitMotion, followSelection } from "./motion";

export default function App() {
  useEffect(followSelection, []);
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
  useCloudFeedback(cloud);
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

  const [focusTask, setFocusTask] = useState<{ id?: string; cloud?: boolean; attention?: boolean } | null>(null);
  // 从任务卡超额引导跳到云端中心时记下原任务：付款/兑换到账后回到它继续操作
  const [returnTask, setReturnTask] = useState<{ id: string; name: string } | null>(null);
  // 新建任务时用上下文弹窗保留草稿，其他入口进入会员页：任务卡超额引导带原任务（到账后回到它），新建任务里的入口不带；
  // 点侧栏档位徽章直接开会员卡概览（tab = overview），其余入口默认落在套餐比较；
  // dialog 让概览里的「兑换会员码 / 通知记录」直达对应内部弹窗，renew 用于到期条一键续费
  const [upgrade, setUpgrade] = useState<{
    task?: { id: string; name: string };
    tab?: MembershipTab;
    dialog?: "redeem" | "notices";
    renew?: RenewalQuote;
    fromEditor?: boolean;
  } | null>(null);
  // 递增一次 = 侧栏「云端」入口要求云端中心回到概览并定位到会员卡
  const [cloudFocus, setCloudFocus] = useState(0);
  const [focusRun, setFocusRun] = useState<LogTarget | null>(null);
  const [focusConnectionId, setFocusConnectionId] = useState<string | null>(null);
  function viewTask(id: string) { navigate("plan"); setFocusTask({ id }); }
  const [view, setView] = useState<View | "cloud" | "membership">("plan");
  const [sidebarCollapsed, setSidebarCollapsed] = useState(() => {
    try { return localStorage.getItem("timerbox.sidebarCollapsed") === "true"; }
    catch { return false; }
  });
  const [narrow, setNarrow] = useState(() => window.innerWidth <= 760);
  const [expandNarrow, setExpandNarrow] = useState(false);
  useEffect(() => {
    function resize() {
      setNarrow(window.innerWidth <= 760);
      if (window.innerWidth > 760) setExpandNarrow(false);
    }
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const collapsed = narrow ? !expandNarrow : sidebarCollapsed;
  function collapseSidebar(next: boolean) {
    // 窄窗临时展开不改写正常窗口的偏好。
    if (narrow) return setExpandNarrow(!next);
    setSidebarCollapsed(next);
    try { localStorage.setItem("timerbox.sidebarCollapsed", String(next)); } catch { /* 仅本次生效 */ }
  }
  const [sky, setSky] = useState(() => {
    try { return localStorage.getItem("timerbox.sky") || "auto"; } catch { return "auto"; }
  });
  const [settingsCategory, setSettingsCategory] = useState<SettingsCategory>("general");
  const [settingsLocation, setSettingsLocation] = useState<SettingsLocation | null>(null);
  const previousWorkspace = useRef<{ view: Exclude<View, "settings"> | "cloud" | "membership"; top: number }>({ view: "plan", top: 0 });
  const [adminSection, setAdminSection] = useState(false);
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
  function closeCreate() {
    // 保存、放弃和 Esc 都从同一个入口收尾，授权及云端交接不依赖动画完成。
    exitMotion(document.querySelector<HTMLElement>(".create-card"), () => {
      setNewCheckin(null);
      setTaskPreset(null);
      setShowAddTask(false);
    });
  }
  const beforeCreate = useRef<Set<string> | null>(null);
  useEffect(() => {
    if (showAddTask && !beforeCreate.current) beforeCreate.current = new Set(data.cfg.tasks.map(t => t.id));
    if (!showAddTask && beforeCreate.current) {
      const created = data.cfg.tasks.find(t => !beforeCreate.current!.has(t.id));
      if (created) {
        setFocusTask({ id: created.id });
      }
      beforeCreate.current = null;
    }
  }, [showAddTask, data.cfg.tasks]);
  const [taskPreset, setTaskPreset] = useState<TaskCreatePreset | null>(null);
  const [newCheckin, setNewCheckin] = useState<NewCheckin | null>(null);
  const main = useRef<HTMLElement>(null);
  const checkinForm = useRef<HTMLFormElement>(null);
  // 运行时只建一次：它只是把调用转给 Tauri 命令，不保存状态
  const runtime = useMemo(() => createAgentRuntime(), []);
  const agentOpener = useRef<HTMLElement | null>(null);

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
  // 用创建命令返回的 ID 交接，不能拿列表差集猜账号；失败的任务保持暂停或等待云端回执。
  async function finishCloud(ids: string[]) {
    const failed: string[] = [];
    for (const id of ids) {
      try {
        await api.setTaskCloud(id, true, true);
      } catch (error) {
        failed.push(String(error));
      }
    }
    await data.loadAll();
    cloud.reload();
    void cloud.refreshDashboard();
    if (failed.length) {
      notify(`已保留计划，${failed.length} 条云端交接未确认，请在列表查看或重试：${failed[0]}`, "error");
    } else {
      if (ids.length) taskSaved();
      notify(ids.length > 1 ? `已创建 ${ids.length} 条云端任务` : "已创建云端任务，本机不再执行");
    }
  }
  const site = useSiteActions({
    finishCloud,
    cfg: data.cfg,
    status: data.status,
    templates: data.templates,
    setTemplates: data.setTemplates,
    newCheckin,
    setNewCheckin,
    setShowAddTask: open => open ? setShowAddTask(true) : closeCreate(),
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
  const { mode, setMode, dark } = useTheme();
  // 无边框窗口的顶栏自己接管拖拽（内置 drag region 会在激活那一下就把窗口拖走）
  const onTitlebarDrag = useTitlebarDrag();

  function navigate(next: Exclude<View, "settings"> | "cloud" | "membership") {
    setAdminSection(false);
    if (view === next) return;
    if (next !== "logs") setFocusRun(null);
    if (next !== "membership") setUpgrade(null);
    if (next !== "cloud") setReturnTask(null);
    if (main.current) main.current.scrollTop = 0;
    setView(next);
  }

  function selectSettings(category: SettingsCategory, target?: SettingsLocation["target"]) {
    if (view !== "settings") {
      previousWorkspace.current = { view, top: main.current?.scrollTop ?? 0 };
      setView("settings");
    }
    setSettingsCategory(category);
    setSettingsLocation(target ? { target } : null);
    if (main.current) main.current.scrollTop = 0;
  }

  function returnToWorkspace() {
    const { view: back, top } = previousWorkspace.current;
    setView(back);
    requestAnimationFrame(() => { if (main.current) main.current.scrollTop = top; });
  }

  function openHistory() {
    selectSettings("about");
    setAboutFocus(value => value + 1);
    markSeen();
    setUnread(0);
  }

  function openAgentSettings() {
    selectSettings("ai");
    setAiFocus(value => value + 1);
  }

  /** 打开后立即允许输入，招手和读取模型设置都不阻塞会话。 */
  function openAgent() {
    petEvent({ type: "greet", greeting: "greet", now: Date.now() });
    agentOpener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setAgentOpen(true);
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
    (["listening", "speaking"] as PetState[]).forEach((state) => {
      petEvent({ type: "leave", state, now: Date.now() });
    });
    petEvent({ type: "panel", open: false, now: Date.now() });
    petEvent({ type: "greet", greeting: "bye", now: Date.now() });
    setAgentOpen(false);
  }

  // 每次进入应用都从干净的玥玥状态开始（上一个窗口卸载后状态机还在模块里）
  useEffect(() => {
    resetPet();
  }, []);
  useEffect(() => {
    if (!agentOpen) {
      agentOpener.current?.focus({ preventScroll: true });
      agentOpener.current = null;
    }
  }, [agentOpen]);
  useEffect(trackPetActivity, []);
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
  const agentPage: AgentPage = view === "membership" ? "cloud" :
    view === "accounts" || view === "logs" || view === "settings" || view === "cloud" ? view : "plan";
  const greet = () => approachPet();
  // 这次启动读配置时出的状况：读不出来时界面上的账号和任务只是个替身，必须说清楚
  const configNotes = data.status?.config_notes ?? [];
  const floatingPet = useSyncExternalStore(subscribeLocalAgentStorage, () => !!loadLocalPreferences().floatingPet);
  const petScale = useSyncExternalStore(subscribeLocalAgentStorage, () => loadLocalPreferences().petScale);
  const petPending = view === "plan" ? planPending : [];
  // 侧栏云端入口的档位徽章：只看 dashboard 内嵌的会员状态（旧服务端缺字段 / 未登录 → null，不额外请求）
  const tierBadge = membershipBadge(cloud.dashboard?.membership);

  // 点侧栏「云端」：进云端中心并回到概览、定位会员摘要卡（用户可能上次停在执行记录等分区）
  const trial = cloud.dashboard?.email === cloud.cloud?.account_email ? cloud.dashboard?.membership?.trial : null;
  const entry = cloud.cloud && !cloud.cloud.logged_in ? "登录 / 注册" : trialLabel(trial);
  const localHosted = cfg.tasks.filter(t => t.cloud);
  async function returnAll() {
    if (data.unsaved.current.size) throw new Error("请先保存本地修改");
    if (!window.confirm("将本机的 " + localHosted.length + " 项云端任务切回本地？其他设备不受影响。切回后请保持电脑开机并运行 TimerBox。")) return;
    const failed: string[] = [];
    for (const task of localHosted) {
      try { await api.setTaskCloud(task.id, false); }
      catch (err) { failed.push(task.name + " · " + String(err)); }
    }
    await data.loadAll();
    cloud.reload();
    await cloud.refreshDashboard();
    if (failed.length) throw new Error("已切回 " + (localHosted.length - failed.length) + " 项，" + failed.length + " 项未确认。" + failed[0]);
    notify("本机的 " + localHosted.length + " 项任务已切回本地");
  }

  function openCloud() {
    navigate("cloud");
    setCloudFocus((value) => value + 1);
  }

  // 云端中心会员摘要卡的入口：统一进入会员页并落到对应位置
  function openMembership(target: MembershipOpenTarget) {
    navigate("membership");
    const task = returnTask ?? undefined;
    if (target === "redeem" || target === "notices") {
      setUpgrade({ tab: "overview", dialog: target, task });
      return;
    }
    if (typeof target === "object") {
      setUpgrade({ tab: "overview", renew: target, task });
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

  const service = !data.ready ? "正在读取配置" : !data.status ? "本地状态未知"
    : configNotes.length ? "配置需要检查" : data.running ? "任务执行中" : "本地服务运行正常";
  const summary = data.ready ? `${enabledTasks.length} 项定时计划 · ${enabledAccounts} 个已启用账号${boundSites ? ` · ${boundSites} 个站点账号` : ""}` : service;
  const toggleLabel = collapsed ? "展开侧边栏" : "收起侧边栏";
  const themeLabel = dark ? "切换浅色" : "切换深色";
  const settings = view === "settings";
  const admin = cloud.dashboard?.is_admin && cloud.dashboard.admin_api && cloud.cloud?.logged_in && cloud.cloud.paired &&
    (!cloud.cloud.account_email || cloud.dashboard.email === cloud.cloud.account_email);
  const managing = view === "cloud" && admin && adminSection;
  useEffect(() => {
    if (!admin) setAdminSection(false);
  }, [admin]);

  return (
    <div data-screen={managing ? "admin" : view} className={`app shell-redesign ${agentOpen ? "chatting" : ""} ${collapsed ? "sidebar-collapsed" : "sidebar-expanded"}`} data-platform={isMacRuntime() ? "mac" : "desktop"}
      style={{ "--pet-scale": petScale } as React.CSSProperties}>
      <aside className="app-sidebar" aria-label="应用侧边栏" id="app-sidebar">
        <div className="sidebar-brand" onMouseDown={onTitlebarDrag} data-tauri-drag-region="false">
          <img className="brand-mark" src={`${import.meta.env.BASE_URL}timerbox.svg`} alt="" draggable={false} />
          <span className="sidebar-brand-name">TimerBox</span>
        </div>
        {settings ? (
          <SettingsDirectory category={settingsCategory} collapsed={collapsed} onExpand={() => collapseSidebar(false)}
            onBack={returnToWorkspace} onSelect={selectSettings} />
        ) : <>
          <div className="sidebar-caption">工作区</div>
          <nav className="sidebar-nav" aria-label="工作区">
            {VIEWS.filter(item => item.id !== "settings").map(({ id, label, icon: Icon }) => (
              <button key={id} title={label} aria-label={label} aria-controls={`view-${id}`}
                aria-current={view === id ? "page" : undefined} onClick={() => navigate(id)}>
                <Icon size={17} /><span>{label}</span>
              </button>
            ))}
            <button
              type="button"
              className="cloud-entry"
              aria-current={view === "cloud" && !managing ? "page" : undefined}
              aria-controls="view-cloud"
              title={tierBadge?.title ?? "云端"}
              aria-label={tierBadge ? `云端，${tierBadge.title}` : collapsed ? "云端" : undefined}
              onClick={openCloud}
            >
              <Cloud size={17} aria-hidden="true" />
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
                className="cloud-tier-entry" aria-controls="view-membership"
                aria-current={view === "membership" ? "page" : undefined}
                title={tierBadge.title}
                aria-label={`会员中心：${tierBadge.title}`}
                onClick={() => openMembership("overview")}
              >
                <ShieldCheck size={17} /><span>会员</span><CloudTierBadge badge={tierBadge} />
              </button>
            ) : null}
            {admin && <button aria-label="管理" title="管理" aria-current={managing ? "page" : undefined} onClick={() => {
              navigate("cloud");
              if (main.current) main.current.scrollTop = 0;
              setAdminSection(true);
            }}><UsersRound size={17} /><span>管理</span></button>}
          </nav>
          <div className="sidebar-spacer" />
          <div className="sidebar-ai-wrap">
            <button className="sidebar-ai" onClick={openAgent} aria-label="与盒仔玥玥对话" title="与盒仔玥玥对话">
              <img className="sidebar-ai-avatar" src={petAvatar} alt="" />
              <span className="sidebar-ai-copy"><strong>盒仔玥玥</strong><small>点我聊聊 · AI 管家</small></span>
              <span className="sidebar-ai-presence" />
            </button>
          </div>
        </>}
        {/* 更新对话框只挂载一次，切换目录时也能接收强制更新和安装进度。 */}
        <div className="sidebar-bottom">
          {!settings && <button className="sidebar-settings-link" aria-label="设置" title="设置" aria-controls="view-settings"
            onClick={() => unread ? openHistory() : selectSettings("general")}>
            <Settings2 size={17} /><span>设置</span>
            {unread > 0 && <i className="sidebar-alert nav-dot" aria-label={`${unread} 项更新说明`} />}
          </button>}
          <UpdatePanel update={update} />
        </div>
      </aside>
      <div className="app-frame">
        <header className="shell-topbar" data-tauri-drag-region="false" onMouseDown={onTitlebarDrag}>
          <div className="shell-topbar-left">
            <button className="sidebar-collapse" aria-controls="app-sidebar" aria-expanded={!collapsed} aria-label={toggleLabel}
              title={toggleLabel} onClick={() => collapseSidebar(!collapsed)}>
              {collapsed ? <PanelLeftOpen size={17} /> : <PanelLeftClose size={17} />}
            </button>
            {!settings && collapsed && <strong>{{ membership: "会员中心", plan: "计划", accounts: "账号", logs: "执行日志", cloud: managing ? "管理" : "云端中心" }[view]}</strong>}
          </div>
          <button className="topbar-center-status" title={summary} aria-label={service + "，查看诊断"}
            onClick={() => selectSettings("about", "diagnostics")}>
            {data.status && !configNotes.length && <i className="service-live-dot" />}{service}
          </button>
          {planPending.length > 0 && <button className="btn btn-ghost btn-sm pending-entry" onClick={() => { navigate("plan"); setFocusTask({ attention: true }); }}
            title={planPending.slice(0, 3).join("；")}><CircleAlert size={15} />待处理 {planPending.length}</button>}
          {entry && <button className="btn btn-ghost btn-sm trial-entry" onClick={openCloud} title="查看云端托管与账号"><Cloud size={14} />{entry}</button>}
          <button className="shell-theme-toggle" aria-label={themeLabel} title={themeLabel} onClick={() => setMode(dark ? "light" : "dark")}>
            {dark ? <Sun size={16} /> : <Moon size={16} />}
          </button>
          <WindowControls />
        </header>
        <main className="app-main shell-main" ref={main}>
        <PageCompanion>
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

          <PlanView
            onOpenCloud={openCloud}
            sky={sky}
            active={view === "plan"}
            tasks={cfg.tasks}
            focusTask={focusTask}
            accounts={cfg.accounts}
            handoffs={cfg.handoffs}
            connections={cfg.site_connections}
            status={data.status}
            last={data.last}
            logs={data.logs}
            onOpenLogs={() => { setFocusRun({ id: null }); navigate("logs"); }}
            onViewLog={(id) => {
              navigate("logs");
              setFocusRun({ id });
            }}
            running={data.running}
            runningTaskId={data.runningTaskId}
            templates={data.templates}
            onTemplates={data.setTemplates}
            showAddTask={showAddTask}
            onFinishCloud={finishCloud}
            onOpenAddTask={(preset) => {
              const copy = preset?.copy;
              const tpl = copy?.kind === "site-checkin" ? data.templates.find(t => t.id === copy.template) : undefined;
              setNewCheckin(tpl ? { template: tpl.id, method: tpl.methods[0]?.id ?? "" } : null);
              setTaskPreset(preset ?? null);
              setShowAddTask(true);
            }}
            onCloseAddTask={closeCreate}
            taskPreset={taskPreset}
            newCheckin={newCheckin}
            onNewCheckin={setNewCheckin}
            onAddTask={async (kind, target, binding, plan) => {
              const id = await site.addTask(kind, target, binding, plan);
              // 云端交接单独确认，站点绑定则等待完成事件。关闭弹窗本身不算创建成功。
              if (id && !plan?.start_paused) taskSaved();
              return id;
            }}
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
                void cloud.refreshDashboard();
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
            onUpgradeMember={(task) => {
              if (task) navigate("membership");
              setUpgrade(task ? { task: { id: task.id, name: task.name } } : { fromEditor: true });
            }}
            upgrading={upgrade != null}
            cloud={cloud}
            confirmRemove={tasks.confirmRemove}
            confirmOrphan={site.confirmRemoveConnection}
            onCreateTaskFor={(c) => void site.createTaskFor(c)}
            onRemoveConnection={(c) => void site.removeConnection(c)}
            onNotify={notify}
            onPendingChange={reportPlanPending}
            pet={<PetStageLive view="plan" paused={agentOpen || showAddTask || view !== "plan"} pending={petPending} onGreet={greet} onOpen={openAgent} />}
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
            onAddDaily={(dailySite: DailySite, targetId?: string) => {
              accounts.closeAdd();
              setNewCheckin(null);
              setTaskPreset({ kind: "daily-checkin", dailySite, targetId });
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

          <LogsView tasks={cfg.tasks} focusRun={focusRun} onViewTask={viewTask} active={view === "logs"} logs={data.logs} last={data.last} onClear={doClearLogs} />

          <SettingsView sky={sky} onSkyChange={value => {
            setSky(value);
            try { localStorage.setItem("timerbox.sky", value); } catch { /* 仅本次有效 */ }
          }} mode={mode} onModeChange={setMode} onOpenCloud={() => navigate("cloud")}
            category={settingsCategory}
            location={settingsLocation}
            active={view === "settings"}
            notifications={cfg.task_notifications ?? true}
            onNotifications={tasks.setTaskNotifications}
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

          {upgrade && (
            <MembershipUpgradeDialog
              inline={!upgrade.fromEditor}
              onOpenLogs={() => { setFocusRun(null); navigate("logs"); }}
              active={view === "membership"}
              cloud={cloud}
              initialTab={upgrade.tab ?? "plans"}
              initialDialog={upgrade.dialog}
              autoRenew={upgrade.renew}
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
          <CloudCenterView onViewCloudTasks={() => { navigate("plan"); setFocusTask({ cloud: true }); }}
            active={view === "cloud"}
            localCount={localHosted.length} onReturnLocal={returnAll}
            onCreateCloud={() => {
              navigate("plan");
              setNewCheckin(null);
              setTaskPreset({ kind: "daily-checkin", dailySite: "workbuddy", cloud: true });
              setShowAddTask(true);
            }}
            managing={!!managing} focusSignal={cloudFocus}
            cloud={cloud}
            onOpenLogs={(run) => { setFocusRun(run ? { id: "cloud-" + run.id, cloudRun: run } : null); navigate("logs"); }}
            onOpenMembership={openMembership}
            onNotify={notify}
          />
            </>
          )}
        </div>
        {data.ready && floatingPet && view !== "plan" && <div className="pet-dock">
          <PetStageLive floating paused={agentOpen || showAddTask} view={view} pending={petPending} onGreet={greet} onOpen={openAgent} />
        </div>}
        </PageCompanion>
        </main>
      </div>

      <AgentPanel
        open={agentOpen}
        page={agentPage}
        logs={data.logs}
        membership={view === "membership"}
        source={agentSource}
        modelName={agentModel}
        runtime={runtime}
        accounts={cfg.accounts}
        collapsed={collapsed}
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
