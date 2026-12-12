import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  CalendarClock, Check, CircleAlert, Clock3, FileText, History, Info, KeyRound, Minus,
  Monitor, Moon, Play, Plus, Settings2, Sun, Trash2, UserRound, UsersRound, X,
} from "lucide-react";
import {
  api,
  maskUser,
  KIND_LABEL,
  type Account,
  type AccountResult,
  type AppConfig,
  type BindComplete,
  type CheckinResult,
  type LastRun,
  type RunRecord,
  type Schedule,
  type SiteCheckinTask,
  type SiteConnection,
  type SiteTemplate,
  type Status,
  type TaskConfig,
  type TaskKind,
  type TaskPatch,
  type UnverifiedDay,
} from "./api";
import TaskCard from "./TaskCard";
import ScheduleOverview from "./ScheduleOverview";
import { checkinDetail, checkinLabel, checkinMessage, checkinTone, taskCanRun } from "./checkin";
import { GAP_LIMIT, normalizeConfig } from "./normalize";
import { SETTINGS_EDIT, accountEdit, mergeRemote, taskEdit, type PendingEdits } from "./remoteMerge";
import UpdatePanel from "./UpdatePanel";
import { MODE_HINT, MODE_LABEL, THEME_MODES, useTheme } from "./theme";
import { useUpdate } from "./useUpdate";
import { useTwoStep } from "./useTwoStep";
import "./App.css";

const DEFAULT_CFG: AppConfig = {
  schema: 2,
  accounts: [],
  tasks: [],
  sleep_gap_secs: 15,
  autostart: true,
  site_connections: [],
};

const VIEWS = [
  { id: "plan", label: "计划", icon: CalendarClock },
  { id: "accounts", label: "账号", icon: UsersRound },
  { id: "logs", label: "执行日志", icon: History },
  { id: "settings", label: "设置", icon: Settings2 },
] as const;
type View = (typeof VIEWS)[number]["id"];
const THEME_ICONS = { system: Monitor, light: Sun, dark: Moon };

interface LiveResult {
  task_id: string;
  task_name?: string;
  trigger: string;
  success: number;
  failed: number;
  results: AccountResult[];
  message?: string;
  /** 站点签到任务的结论 */
  checkin?: CheckinResult | null;
}

/**
 * 签到绑定表单里选好的站点与登录方式。
 * `task` 有值：从任务卡片的「绑定账号」进来，绑定后把那个任务指向新授权；
 * 没有值：新建签到任务。
 */
interface NewCheckin {
  template: string;
  method: string;
  task?: string;
}

export default function App() {
  const [cfg, setCfg] = useState<AppConfig>(DEFAULT_CFG);
  const [logs, setLogs] = useState<RunRecord[]>([]);
  const [status, setStatus] = useState<Status | null>(null);
  const [last, setLast] = useState<LastRun | null>(null);
  /** 刚点了「执行」、后端还没登记上「正在执行」的那一小段时间 */
  const [pendingRun, setPendingRun] = useState(false);
  // 「正在执行」以后端的登记为准：主窗口在任务跑到一半时重建，开始事件早就发过了，
  // 靠配对开始/结束事件会一直显示「没在跑」。
  const running = pendingRun || status?.running != null;
  /** 还没提交的输入。后台重新读配置时要把它们留住 */
  const unsaved = useRef<PendingEdits>(new Set());
  const [toast, setToast] = useState<string | null>(null);
  const [newUser, setNewUser] = useState("");
  const [newPwd, setNewPwd] = useState("");
  const [showAdd, setShowAdd] = useState(false);
  const [showAddTask, setShowAddTask] = useState(false);
  const [view, setView] = useState<View>("plan");
  const [now, setNow] = useState(() => new Date());
  const [templates, setTemplates] = useState<SiteTemplate[]>([]);
  const [newCheckin, setNewCheckin] = useState<NewCheckin | null>(null);
  const main = useRef<HTMLElement>(null);

  function navigate(next: View) {
    if (view === next) return;
    if (main.current) main.current.scrollTop = 0;
    setView(next);
  }

  // 有未提交的账号表单时告诉后端：关窗要「隐藏」而不是「销毁」。
  // 销毁能省下整个 WebView2 进程组（约 90MB），但会丢掉 DOM 状态 ——
  // 用户刚敲的邮箱和密码只在 React state 里，后端一无所知，丢了没法找回。
  // 切换页面会保留打开的表单；只有用户主动收起后，才不再为该草稿保留窗口。
  // 失败静默：后端未就绪时最坏退化成「关窗就销毁」，与改造前行为一致。
  useEffect(() => {
    const pending = showAdd && (newUser.trim() !== "" || newPwd !== "");
    api.setWindowDirty(pending).catch(() => {});
  }, [showAdd, newUser, newPwd]);

  // toast 的定时器要能被下一条消息取消：否则 3.2 秒内连弹两条时，
  // 第一条的定时器会把**第二条**提前清掉，用户看到一闪而过。
  const toastTimer = useRef<number | null>(null);
  const notify = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => {
      setToast(null);
      toastTimer.current = null;
    }, 3200);
  }, []);
  // 卸载时清掉，别让定时器在组件消失后还去 setState
  useEffect(() => () => {
    if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
  }, []);

  // 更新状态机。传入 notify 以便失败时复用同一个 toast 通道
  const update = useUpdate(notify);
  // 界面主题：自动 / 浅色 / 深色，选择存 localStorage，首帧由 theme-boot.js 应用
  const { mode, setMode } = useTheme();

  const refreshStatus = useCallback(async () => {
    try {
      const s = await api.getStatus();
      setStatus(s);
      setLast(s.last);
      // 没有任务在跑，点「执行」时立的那块占位才可以撤
      if (!s.running) setPendingRun(false);
    } catch (e) {
      notify(`读取状态失败: ${e}`);
    }
  }, [notify]);

  const refreshLogs = useCallback(async () => {
    try {
      setLogs(await api.getLogs());
    } catch {
      /* 首次无日志文件 */
    }
  }, []);

  /** 最新的配置。回调里读它，不读闭包里那份可能已经旧了的 state */
  const cfgRef = useRef(cfg);
  cfgRef.current = cfg;

  /** 后端的配置回到界面。有没提交的输入时只更新其余部分，不整份替换。 */
  const refreshConfig = useCallback(async (): Promise<AppConfig | null> => {
    try {
      const remote = await api.getConfig();
      const next = mergeRemote(cfgRef.current, remote, unsaved.current);
      setCfg(next);
      return next;
    } catch (e) {
      notify(`读取配置失败: ${e}`);
      return null;
    }
  }, [notify]);

  const loadAll = useCallback(async () => {
    await refreshConfig();
    await refreshStatus();
    await refreshLogs();
  }, [refreshConfig, refreshStatus, refreshLogs]);

  /** 绑定结束：成败都会改界面状态（授权、任务的启用与否），配置重新读一遍。 */
  const onBindComplete = useCallback(
    async (p: BindComplete) => {
      const next = await refreshConfig();
      await refreshStatus();
      await refreshLogs();
      if (!p.ok) {
        notify(`绑定没有完成：${p.error ?? "未知原因"}`);
        return;
      }
      const label = p.receipt ? ` · ${checkinLabel(p.receipt)}` : "";
      if (p.created) {
        // 任务由后端随授权记录一起建好了，不靠这条事件；这里只是说一声
        const note =
          p.receipt?.code === "checked-in"
            ? "，首次登录已领到今天的额度"
            : p.captured === false
              ? "（未捕获到授权回调，只确认了站点已登录）"
              : "";
        notify(`已创建「${p.site} 签到」任务${note}${label}`);
        return;
      }
      const task = p.task ? next?.tasks.find((t) => t.id === p.task) : undefined;
      const who = `「${p.site}」${p.reauth ? "已重新授权" : "已绑定"} ${p.account ?? ""}${label}`;
      // 只有「被应用暂停」的任务会随绑定恢复。用户自己关掉的还是关着的：
      // 不说一声，他会以为绑定没生效。
      const stillPaused = task && !task.enabled ? `。「${task.name}」仍是暂停状态，确认无误后请手动打开` : "";
      notify(`${who}${stillPaused}`);
    },
    [refreshConfig, refreshStatus, refreshLogs, notify],
  );

  useEffect(() => {
    loadAll();
    // 站点模板是内置数据，读一次就够
    api.listCheckinTemplates().then(setTemplates).catch((e) => notify(`读取签到模板失败: ${e}`));
    // 跑没跑完只看后端的登记：占位由 refreshStatus 在「没有任务在跑」时撤，
    // 这样一个接一个跑的多任务之间不会闪一下「没在跑」
    const offStart = listen("run-start", () => {
      refreshStatus();
    });
    const offDone = listen("run-complete", (event) => {
      const p = event.payload as LiveResult;
      if (p.checkin) {
        // 签到的结论是一整句话，照原样说
        const who = p.task_name ? `「${p.task_name}」` : "";
        notify(`${who}${checkinMessage(p.checkin.outcome)}`);
      } else {
        const who = p.task_name ? `「${p.task_name}」` : "";
        notify(
          `${who}执行完成：成功 ${p.success} / 失败 ${p.failed}${
            p.message ? ` · ${p.message}` : ""
          }`
        );
      }
      // 签到可能暂停了任务、或把授权标成失效：界面上的配置要跟上。
      // 用户敲到一半的输入不能被这次重读抹掉（见 mergeRemote）。
      if (p.checkin) void refreshConfig();
      // 「执行全部」是一个接一个跑的：这次结束不代表都结束了，跑没跑完看后端的登记
      refreshStatus();
      refreshLogs();
    });
    const offBind = listen("site-bind-complete", (event) => {
      void onBindComplete(event.payload as BindComplete);
    });
    return () => {
      offStart.then((f) => f());
      offDone.then((f) => f());
      offBind.then((f) => f());
    };
  }, [loadAll, notify, refreshStatus, refreshLogs, refreshConfig, onBindComplete]);

  // 复用状态刷新节拍，让时间尺在跨过午夜时也能切到新一天的计划。
  useEffect(() => {
    const id = window.setInterval(() => {
      setNow(new Date());
      refreshStatus();
    }, 30_000);
    return () => window.clearInterval(id);
  }, [refreshStatus]);

  /** 保存配置。失败要回滚界面，否则显示与磁盘不一致 */
  async function persist(next: AppConfig) {
    const safe = normalizeConfig(next);
    setCfg(safe);
    try {
      await api.saveConfig(safe);
      await refreshStatus();
    } catch (e) {
      notify(`保存失败: ${e}`);
      await loadAll();
    }
  }

  function patchTask(id: string, patch: TaskPatch) {
    // 这个任务上开始有没提交的输入了：后台重读配置时要留住它
    unsaved.current.add(taskEdit(id));
    setCfg((prev) => ({
      ...prev,
      tasks: prev.tasks.map((t) => (t.id === id ? { ...t, ...patch } : t)),
    }));
  }

  function patchSchedule(id: string, patch: Partial<Schedule>) {
    unsaved.current.add(taskEdit(id));
    setCfg((prev) => ({
      ...prev,
      tasks: prev.tasks.map((t) =>
        t.id === id ? { ...t, schedule: { ...t.schedule, ...patch } } : t
      ),
    }));
  }

  function commitCfg() {
    // 这次提交会把整份配置存下去，之前记下的「还没提交」到此为止
    unsaved.current.clear();
    // 用函数式读取最新状态：onBlur 与 onChange 可能在同一帧内连续触发
    setCfg((cur) => {
      persist(cur);
      return cur;
    });
  }

  function updateAccount(user: string, patch: Partial<Account>) {
    if (patch.password !== undefined) unsaved.current.add(accountEdit(user));
    setCfg((prev) => ({
      ...prev,
      accounts: prev.accounts.map((a) => (a.user === user ? { ...a, ...patch } : a)),
    }));
  }

  /** 密码单向下行：输入新值才提交，空值表示不修改 */
  async function savePassword(user: string) {
    const acc = cfg.accounts.find((a) => a.user === user);
    if (!acc || !acc.password) return;
    // 密码存没存上，输入框都该回到「密码已保存」：重读配置时别再把它留住
    unsaved.current.delete(accountEdit(user));
    try {
      await api.setPassword(user, acc.password);
      await loadAll();
      notify("密码已更新");
    } catch (e) {
      notify(`密码保存失败: ${e}`);
      await loadAll();
    }
  }

  async function addAccount() {
    const u = newUser.trim();
    const p = newPwd;
    if (!u || !p) {
      notify("账号和密码不能为空");
      return;
    }
    try {
      await api.addAccount(u, p);
      await loadAll();
      setNewUser("");
      setNewPwd("");
      setShowAdd(false);
      notify("账号已添加");
    } catch (e) {
      notify(`添加失败: ${e}`);
    }
  }

  async function removeAccount(user: string) {
    try {
      await api.removeAccount(user);
      await loadAll();
      notify("账号已移除");
    } catch (e) {
      notify(`移除失败: ${e}`);
    }
  }

  async function toggleAccount(user: string, enabled: boolean) {
    updateAccount(user, { enabled });
    try {
      await api.setAccountEnabled(user, enabled);
    } catch (e) {
      // 乐观更新失败必须回滚：否则界面显示「已停用」而磁盘仍是启用，
      // 用户以为关掉了，定时任务照跑。与 toggleAutostart 保持同一纪律。
      updateAccount(user, { enabled: !enabled });
      notify(`切换失败: ${e}`);
    }
  }

  async function addTask(kind: TaskKind) {
    // 签到要先绑定站点账号：任务在绑定成功之后才建
    if (kind === "site-checkin") {
      if (templates.length === 0) {
        notify("签到模板还没有加载出来，请稍后再试");
        api.listCheckinTemplates().then(setTemplates).catch(() => {});
        return;
      }
      const first = templates[0];
      setNewCheckin((cur) => ({
        template: cur?.template ?? first.id,
        method: cur?.method ?? first.methods[0]?.id ?? "",
      }));
      return;
    }
    setNewCheckin(null);
    try {
      const id = await api.addTask("", kind);
      await loadAll();
      setShowAddTask(false);
      notify(`已添加「${KIND_LABEL[kind]}」任务`);
      return id;
    } catch (e) {
      notify(`添加任务失败: ${e}`);
    }
  }

  /** 打开专用浏览器窗口做站点登录。进度靠 status.binding 显示，结果经事件回来。 */
  async function startBind(
    template: string,
    method: string,
    opts: { connection?: string; task?: string; newTask?: boolean } = {},
  ): Promise<boolean> {
    try {
      await api.startSiteBind(template, method, opts);
      // 后端已记下「绑定进行中」，状态条里就有横幅
      await refreshStatus();
      return true;
    } catch (e) {
      notify(`无法开始绑定: ${e}`);
      return false;
    }
  }

  /**
   * 提交签到绑定表单。新建任务的，任务由后端随授权记录一起建（不靠完成事件）；
   * 从任务卡片进来的，把那个任务指向新的授权。
   */
  async function createCheckin() {
    const tpl = templates.find((t) => t.id === newCheckin?.template);
    const method =
      tpl?.methods.find((m) => m.id === newCheckin?.method) ?? tpl?.methods[0];
    if (!tpl || !method) return;
    const task = newCheckin?.task;
    // 没开始成（比如已有一个绑定在进行）：表单留着，选到一半的东西不丢
    if (!(await startBind(tpl.id, method.id, task ? { task } : { newTask: true }))) return;
    setNewCheckin(null);
    setShowAddTask(false);
  }

  /** 从任务卡片进来：待授权的重新绑定，失效的重新登录（必须还是同一个账号）。 */
  function bindFromTask(task: SiteCheckinTask, mode: "bind" | "reauth") {
    if (status?.binding) {
      notify("已有账号绑定正在进行");
      return;
    }
    const tpl = templates.find((t) => t.id === task.template);
    if (!tpl) {
      notify("找不到这个站点的模板");
      return;
    }
    // 重新登录必须是同一个账号，沿用上次的登录方式；模板已经不带这个方式时退回第一种
    const preferred =
      mode === "reauth"
        ? cfg.site_connections.find((c) => c.id === task.connection)?.login_method
        : undefined;
    const method = tpl.methods.some((m) => m.id === preferred)
      ? preferred
      : tpl.methods[0]?.id;
    if (!method) {
      notify("找不到这个站点的登录方式");
      return;
    }
    // 重新绑定的是新账号：站点有好几种登录方式时让用户自己挑，不替他定第一种
    if (mode === "bind" && tpl.methods.length > 1) {
      setNewCheckin({ template: tpl.id, method, task: task.id });
      setShowAddTask(true);
      checkinForm.current?.scrollIntoView({ block: "center" });
      return;
    }
    void startBind(
      tpl.id,
      method,
      mode === "reauth"
        ? { connection: task.connection, task: task.id }
        : { task: task.id },
    );
  }

  async function cancelBind() {
    try {
      await api.cancelSiteBind();
    } catch (e) {
      notify(`取消失败: ${e}`);
    }
  }

  async function unbindSite(task: SiteCheckinTask) {
    try {
      await api.unbindSiteAccount(task.connection);
      await loadAll();
      notify(`已解除「${task.name}」的站点授权，任务保留为待授权`);
    } catch (e) {
      notify(`解除授权失败: ${e}`);
    }
  }

  // 两段式确认的删除：第一次点只是进入待确认，第二次（隔一小会儿的）才真删。
  // 比 window.confirm 温和，也不会像原生弹窗那样在 Tauri 里阻塞主线程。
  const [confirmRemove, tapRemove] = useTwoStep<string>();

  async function removeTask(t: TaskConfig) {
    const tap = tapRemove(t.id);
    if (tap === "arm") {
      notify(`再点一次「删除」以确认移除「${t.name}」`);
      return;
    }
    if (tap === "ignored") return;
    try {
      await api.removeTask(t.id);
      await loadAll();
      // 删掉任务不等于解除授权：那是另一次有意的操作（会清掉浏览器里的登录）。
      // 留下的授权在任务列表底下看得到，也解除得了。
      notify(`已删除「${t.name}」${t.kind === "site-checkin" ? "，它的站点授权还留着，可在下方解除" : ""}`);
    } catch (e) {
      notify(`删除失败: ${e}`);
    }
  }

  /** 点了「执行」：后端把这次运行登记上之前，先由界面占着「执行中」，挡住重复触发 */
  function holdRunning() {
    setPendingRun(true);
    // 兜底：事件和状态都没回来时，别让「执行中…」一直卡着
    window.setTimeout(() => setPendingRun(false), 15_000);
  }

  async function runTask(t: TaskConfig) {
    if (running) return;
    holdRunning();
    try {
      await api.runTask(t.id);
    } catch (e) {
      setPendingRun(false);
      notify(`触发失败: ${e}`);
    }
  }

  async function doRunAll() {
    if (running) return;
    holdRunning();
    try {
      await api.runNow();
    } catch (e) {
      setPendingRun(false);
      notify(`触发失败: ${e}`);
    }
  }

  /** 自启开关以配置为唯一真相：后端会同步写注册表并落盘，失败要回滚界面 */
  async function toggleAutostart(v: boolean) {
    const prev = cfg.autostart;
    setCfg({ ...cfg, autostart: v });
    try {
      await api.setAutostart(v);
      notify(v ? "已开启开机自启" : "已关闭开机自启");
    } catch (e) {
      setCfg({ ...cfg, autostart: prev });
      notify(`开机自启设置失败: ${e}`);
    }
  }

  async function doClearLogs() {
    try {
      await api.clearLogs();
      await refreshLogs();
      // 后端已把 last 置空，状态条必须一起刷新，否则仍显示上一轮结果
      await refreshStatus();
      notify("日志已清空");
    } catch (e) {
      notify(`清空失败: ${e}`);
    }
  }

  const enabledAccounts = cfg.accounts.filter((a) => a.enabled).length;
  const enabledTasks = cfg.tasks.filter((t) => t.enabled && t.schedule.times.length > 0);
  // 「全部执行一次」要有至少一个此刻真能跑的任务：刷步看账号，签到看授权
  const anyRunnable = cfg.tasks.some(
    (t) => t.schedule.times.length > 0 && taskCanRun(t, enabledAccounts, cfg.site_connections),
  );
  const runAllTitle =
    enabledTasks.length === 0
      ? "没有启用中的定时任务"
      : "没有可执行的任务：刷步需要启用的账号，签到需要先绑定站点账号";
  const boundSites = cfg.site_connections.filter((c) => c.auth_state === "ok").length;
  const checkinTpl = templates.find((t) => t.id === newCheckin?.template);
  const statusOf = useMemo(() => {
    const m = new Map<string, Status["tasks"][number]>();
    for (const t of status?.tasks ?? []) m.set(t.task_id, t);
    return m;
  }, [status]);
  // 这次启动读配置时出的状况：读不出来时界面上的账号和任务只是个替身，必须说清楚
  const configNotes = status?.config_notes ?? [];
  const unverified = status?.unverified ?? [];
  // 有授权、却没有任务在用：删过签到任务，或者主窗口在绑定期间被关掉、事件没人收。
  // 不摆出来的话，浏览器里那个还登录着的会话就没人记得、也没处解除。
  const orphanConnections = cfg.site_connections.filter(
    (c) => !cfg.tasks.some((t) => t.kind === "site-checkin" && t.connection === c.id),
  );
  const [confirmRemoveConnection, tapRemoveConnection] = useTwoStep<string>();
  const checkinForm = useRef<HTMLFormElement>(null);

  async function acknowledge(day: UnverifiedDay) {
    try {
      await api.acknowledgeCheckin(day.key);
      await refreshStatus();
      notify(`已记下：${day.site} ${day.business_day} 的签到核对过了`);
    } catch (e) {
      notify(`没有记下核对结果: ${e}`);
    }
  }

  async function createTaskFor(connection: SiteConnection) {
    try {
      await api.addCheckinTask(connection.template, connection.id);
      await loadAll();
      const site = templates.find((t) => t.id === connection.template)?.label ?? connection.template;
      notify(`已创建「${site} 签到」任务`);
    } catch (e) {
      notify(`创建签到任务失败: ${e}`);
    }
  }

  async function removeConnection(connection: SiteConnection) {
    const tap = tapRemoveConnection(connection.id);
    if (tap === "arm") {
      notify("再点一次以确认解除授权：浏览器里的站点登录会一并清除");
      return;
    }
    if (tap === "ignored") return;
    try {
      await api.unbindSiteAccount(connection.id);
      await loadAll();
      notify("已解除站点授权");
    } catch (e) {
      notify(`解除授权失败: ${e}`);
    }
  }

  return (
    <div className="app">
      <header className="topbar">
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
              </button>
            ))}
          </nav>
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
        </div>
      </header>

      <main className="app-main" ref={main}>
        <div className="shell-width workspace">
          {/* 读配置时出的状况放在所有页面之上：它影响的不只是某一页的保存 */}
          {configNotes.length > 0 && (
            <div className={status?.config_readonly ? "notice-banner notice-danger" : "notice-banner notice-warn"} role="alert">
              <CircleAlert size={16} aria-hidden="true" />
              <div className="notice-banner-text">
                <strong>
                  {status?.config_readonly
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
                      <button className="btn btn-ghost btn-sm" onClick={() => acknowledge(day)}>
                        已核对
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            </div>
          )}

          <section id="view-plan" hidden={view !== "plan"} aria-labelledby="plan-heading">
            <div className="page-head">
              <h1 id="plan-heading">任务计划</h1>
              <div className="page-actions">
                {/* 「新建任务」是这一页真正的高频动作，主视觉给它；
                    「全部执行一次」是低频批量操作，降为次级按钮。 */}
                <button
                  className="btn btn-primary"
                  aria-expanded={showAddTask}
                  onClick={() => {
                    // 收起表单时一并丢掉选到一半的签到选项
                    if (showAddTask) setNewCheckin(null);
                    setShowAddTask((value) => !value);
                  }}
                >
                  {showAddTask ? <X size={16} aria-hidden="true" /> : <Plus size={16} aria-hidden="true" />}
                  {showAddTask ? "取消新建" : "新建任务"}
                </button>
                <button
                  className="btn btn-ghost"
                  onClick={doRunAll}
                  disabled={running || !anyRunnable}
                  title={anyRunnable ? undefined : runAllTitle}
                >
                  {running ? <span className="spinner" aria-hidden="true" /> : <Play size={16} aria-hidden="true" />}
                  {running ? "执行中…" : "全部执行一次"}
                </button>
              </div>
            </div>

            <ScheduleOverview now={now} nextRun={status?.next_run ?? "计算中…"} last={last} tasks={cfg.tasks} />

            <section className="list-section" aria-labelledby="tasks-heading">
              <div className="section-heading">
                <h2 id="tasks-heading">任务列表</h2>
                <span>{cfg.tasks.length} 项任务</span>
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
                    <button className="btn btn-ghost btn-sm" onClick={cancelBind}>
                      取消
                    </button>
                  </div>
                )}
                {showAddTask && (
                  <div className="task-kind-form">
                    <span>任务类型</span>
                    {(Object.keys(KIND_LABEL) as TaskKind[]).map((kind) => (
                      <button
                        key={kind}
                        className="btn btn-ghost"
                        aria-pressed={kind === "site-checkin" ? newCheckin !== null : undefined}
                        onClick={() => addTask(kind)}
                      >
                        {KIND_LABEL[kind]}
                      </button>
                    ))}
                  </div>
                )}
                {showAddTask && newCheckin && checkinTpl && (
                  <form
                    className="task-kind-form checkin-form"
                    ref={checkinForm}
                    onSubmit={(event) => {
                      event.preventDefault();
                      void createCheckin();
                    }}
                  >
                    <label className="field">
                      <span>签到站点</span>
                      {newCheckin.task ? (
                        // 从任务卡片进来的：站点跟着那个任务走，改不了
                        <span className="checkin-value">{checkinTpl.label}</span>
                      ) : templates.length > 1 ? (
                        <select
                          value={checkinTpl.id}
                          onChange={(event) => {
                            const next = templates.find((t) => t.id === event.target.value);
                            setNewCheckin({
                              template: event.target.value,
                              method: next?.methods[0]?.id ?? "",
                            });
                          }}
                        >
                          {templates.map((t) => (
                            <option key={t.id} value={t.id}>{t.label}</option>
                          ))}
                        </select>
                      ) : (
                        <span className="checkin-value">{checkinTpl.label}</span>
                      )}
                    </label>
                    <div className="field">
                      <span>登录方式</span>
                      <div className="field-row">
                        {checkinTpl.methods.map((m) => (
                          <button
                            key={m.id}
                            type="button"
                            className="week-pill"
                            aria-pressed={m.id === newCheckin.method}
                            onClick={() => setNewCheckin({ ...newCheckin, method: m.id })}
                          >
                            {m.label}
                          </button>
                        ))}
                      </div>
                    </div>
                    <button type="submit" className="btn btn-primary">
                      {newCheckin.task ? "绑定账号" : "绑定账号并创建"}
                    </button>
                    <p className="hint">
                      {newCheckin.task
                        ? `将打开一个浏览器窗口，请在其中完成 ${checkinTpl.label} 登录，登录成哪个账号，这个任务就用哪个账号。`
                        : `将打开一个浏览器窗口，请在其中完成 ${checkinTpl.label} 登录，任务在绑定成功后创建。`}
                      {checkinTpl.methods.every((m) => !m.verified) &&
                        "这些登录方式还没有在真实账号上完成实测，首次执行请留意日志。"}
                    </p>
                  </form>
                )}
                {cfg.tasks.length > 0 && (
                  <div className="task-column-head" aria-hidden="true">
                    <span>任务</span><span>定时</span><span>操作</span>
                  </div>
                )}
                {cfg.tasks.length === 0 && (
                  <div className="empty">
                    <CalendarClock size={24} aria-hidden="true" />
                    <strong>还没有任务</strong>
                    <span>新建任务后，可以为它设置执行时间。</span>
                  </div>
                )}
                {cfg.tasks.map((task) => (
                  <TaskCard
                    key={task.id}
                    task={task}
                    status={statusOf.get(task.id)}
                    running={running}
                    accountCount={enabledAccounts}
                    connections={cfg.site_connections}
                    templates={templates}
                    binding={status?.binding != null}
                    onChange={(patch) => patchTask(task.id, patch)}
                    onCommit={commitCfg}
                    onChangeSchedule={(patch) => patchSchedule(task.id, patch)}
                    onRun={() => runTask(task)}
                    onRemove={() => removeTask(task)}
                    onBind={bindFromTask}
                    onUnbind={unbindSite}
                    removeArmed={confirmRemove === task.id}
                    onNotify={notify}
                  />
                ))}

                {orphanConnections.length > 0 && (
                  <div className="orphan-list" aria-labelledby="orphan-heading">
                    <div className="orphan-head" id="orphan-heading">
                      已授权、但没有任务在用的站点账号
                    </div>
                    {orphanConnections.map((connection) => {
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
                            onClick={() => createTaskFor(connection)}
                          >
                            创建签到任务
                          </button>
                          {confirmRemoveConnection === connection.id ? (
                            <button
                              className="btn btn-danger btn-sm"
                              title="确认解除授权"
                              onClick={() => removeConnection(connection)}
                            >
                              确认解除授权
                            </button>
                          ) : (
                            <button
                              className="icon-btn icon-danger"
                              title="解除授权"
                              aria-label={`解除 ${site} ${connection.account_label} 的授权`}
                              onClick={() => removeConnection(connection)}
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

          <section id="view-accounts" hidden={view !== "accounts"} aria-labelledby="accounts-heading">
            <div className="page-head">
              <h1 id="accounts-heading">账号</h1>
              <button
                className="btn btn-primary"
                aria-expanded={showAdd}
                onClick={() => setShowAdd((value) => !value)}
              >
                {showAdd ? <X size={16} aria-hidden="true" /> : <Plus size={16} aria-hidden="true" />}
                {showAdd ? "取消添加" : "添加账号"}
              </button>
            </div>

            <div className="panel account-list">
              {showAdd && (
                <form className="add-form" onSubmit={(event) => { event.preventDefault(); void addAccount(); }}>
                  <label className="field">
                    <span>邮箱或手机号</span>
                    <input value={newUser} onChange={(event) => setNewUser(event.target.value)} />
                  </label>
                  <label className="field">
                    <span>Zepp Life 密码</span>
                    <input
                      type="password"
                      autoComplete="new-password"
                      value={newPwd}
                      onChange={(event) => setNewPwd(event.target.value)}
                    />
                  </label>
                  <button type="submit" className="btn btn-primary">保存账号</button>
                </form>
              )}

              {cfg.accounts.length === 0 && !showAdd && (
                <div className="empty">
                  <UsersRound size={24} aria-hidden="true" />
                  <strong>还没有账号</strong>
                  <span>添加 Zepp Life 账号后即可执行刷步任务。</span>
                </div>
              )}
              {cfg.accounts.map((account) => {
                const name = maskUser(account.user);
                return (
                  <div className="account" key={account.user}>
                    <div className="account-identity">
                      <UserRound size={18} aria-hidden="true" />
                      <strong>{name}</strong>
                    </div>
                    <input
                      className="inline-pwd"
                      type="password"
                      value={account.password}
                      placeholder="密码已保存"
                      aria-label={`修改 ${name} 的密码`}
                      title="输入新密码后离开此字段即可保存"
                      onChange={(event) => updateAccount(account.user, { password: event.target.value })}
                      onBlur={() => savePassword(account.user)}
                    />
                    <div className="account-controls">
                      <label className="switch">
                        <input
                          type="checkbox"
                          role="switch"
                          aria-label={`启用账号 ${name}`}
                          checked={account.enabled}
                          onChange={(event) => toggleAccount(account.user, event.target.checked)}
                        />
                        <span className="track" />
                      </label>
                      <button
                        className="icon-btn icon-danger"
                        aria-label={`移除账号 ${name}`}
                        title="移除账号"
                        onClick={() => removeAccount(account.user)}
                      >
                        <Trash2 size={16} aria-hidden="true" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
            <p className="info-line">
              <Info size={16} aria-hidden="true" />
              <span>在 Zepp Life 中绑定微信或支付宝后，步数才能同步到运动页。移除账号会同时清除其登录缓存。</span>
            </p>
          </section>

          <section id="view-logs" hidden={view !== "logs"} aria-labelledby="logs-heading">
            <div className="page-head">
              <h1 id="logs-heading">执行日志</h1>
              <button className="btn btn-ghost" onClick={doClearLogs} disabled={logs.length === 0 && !last}>
                <Trash2 size={16} aria-hidden="true" />清空日志
              </button>
            </div>
            <div className="panel log-list">
              {logs.length === 0 && (
                <div className="empty">
                  <History size={24} aria-hidden="true" />
                  <strong>还没有执行记录</strong>
                  <span>任务执行后，结果会显示在这里。</span>
                </div>
              )}
              {logs.map((record) => {
                // 签到记录没有逐账号的结果列表，结论都在 checkin 里
                const checkin = record.checkin ?? null;
                const tone = checkin ? checkinTone(checkin.outcome) : record.failed === 0 ? "ok" : "warn";
                const iconLabel = tone === "ok" ? "成功" : tone === "warn" ? "需要处理" : "无需处理";
                return (
                  <article className="log-item" key={record.id}>
                    <header className="log-head">
                      <span className={`log-status ${tone}`}>
                        {checkin
                          ? checkinLabel(checkin.outcome)
                          : record.failed === 0
                            ? "成功"
                            : record.success === 0
                              ? "失败"
                              : "部分失败"}
                      </span>
                      <h2>{record.task_name || "刷步"}</h2>
                      <span className="muted">{record.trigger} · {record.time}</span>
                      {checkin ? (
                        <span className="log-user">{checkin.account}</span>
                      ) : (
                        <span className="log-count" title="成功账号数 / 总账号数">
                          {record.success}/{record.results.length}
                        </span>
                      )}
                    </header>
                    {checkin ? (
                      <div className="log-row">
                        {tone === "ok" ? (
                          <Check size={15} className="ok" aria-label={iconLabel} />
                        ) : tone === "warn" ? (
                          <CircleAlert size={15} className="warn" aria-label={iconLabel} />
                        ) : (
                          <Minus size={15} className="muted" aria-label={iconLabel} />
                        )}
                        <span className="log-user">{checkin.site}</span>
                        <span className="log-msg">{checkinDetail(checkin.outcome)}</span>
                        <span />
                      </div>
                    ) : (
                      record.results.map((result, index) => (
                        <div className="log-row" key={index}>
                          {result.success ? <Check size={15} className="ok" aria-label="成功" /> : <CircleAlert size={15} className="warn" aria-label="失败" />}
                          <span className="log-user">{result.user}</span>
                          <span className="log-msg">{result.message}</span>
                          {result.from_cache && <span className="tag">缓存</span>}
                        </div>
                      ))
                    )}
                  </article>
                );
              })}
            </div>
          </section>

          <section id="view-settings" hidden={view !== "settings"} aria-labelledby="settings-heading">
            <div className="page-head">
              <h1 id="settings-heading">设置</h1>
            </div>
            <div className="panel settings-list">
              <div className="setting-row">
                <div>
                  <label htmlFor="autostart">开机自启动</label>
                  <p id="autostart-hint">登录 Windows 后启动 TimerBox，让定时任务继续运行。</p>
                </div>
                <span className="switch">
                  <input
                    id="autostart"
                    type="checkbox"
                    role="switch"
                    aria-describedby="autostart-hint"
                    checked={cfg.autostart}
                    onChange={(event) => toggleAutostart(event.target.checked)}
                  />
                  <span className="track" />
                </span>
              </div>
              <div className="setting-row">
                <div>
                  <label htmlFor="account-gap">任务内账号间隔</label>
                  <p id="account-gap-hint">两次账号执行之间的等待时间，可降低请求过于频繁的概率。</p>
                </div>
                <div className="setting-unit">
                  <input
                    id="account-gap"
                    aria-describedby="account-gap-unit account-gap-hint"
                    type="number"
                    min={0}
                    max={GAP_LIMIT}
                    value={cfg.sleep_gap_secs}
                    onBlur={commitCfg}
                    onChange={(e) => {
                      unsaved.current.add(SETTINGS_EDIT);
                      setCfg({
                        ...cfg,
                        sleep_gap_secs: Number(e.target.value === "" ? cfg.sleep_gap_secs : e.target.value) || 0,
                      });
                    }}
                  />
                  <span id="account-gap-unit">秒</span>
                </div>
              </div>
            </div>
          </section>
        </div>
      </main>

      <footer className="app-footer">
        <div className="footer-inner shell-width">
          <span className="footer-status">
            <Clock3 size={14} aria-hidden="true" />
            {enabledTasks.length} 项定时计划 · {enabledAccounts} 个已启用账号
            {boundSites > 0 ? ` · ${boundSites} 个站点账号` : ""}
          </span>
          <div className="footer-actions">
            <button
              className="footer-button"
              title="用记事本打开日志文件"
              onClick={() => api.openLogFile().catch((e) => notify(`打开日志失败: ${e}`))}
            >
              <FileText size={14} aria-hidden="true" />日志文件
            </button>
            <UpdatePanel update={update} />
          </div>
        </div>
      </footer>

      {toast && <div className="toast" role="status">{toast}</div>}
    </div>
  );
}