import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  CalendarClock, Check, CircleAlert, Clock3, FileText, History, Info, Monitor,
  Moon, Play, Plus, Settings2, Sun, Trash2, UserRound, UsersRound, X,
} from "lucide-react";
import {
  api,
  maskUser,
  KIND_LABEL,
  type Account,
  type AccountResult,
  type AppConfig,
  type LastRun,
  type RunRecord,
  type Schedule,
  type Status,
  type TaskConfig,
  type TaskKind,
} from "./api";
import TaskCard from "./TaskCard";
import ScheduleOverview from "./ScheduleOverview";
import { GAP_LIMIT, normalizeConfig } from "./normalize";
import UpdatePanel from "./UpdatePanel";
import { MODE_HINT, MODE_LABEL, THEME_MODES, useTheme } from "./theme";
import { useUpdate } from "./useUpdate";
import "./App.css";

const DEFAULT_CFG: AppConfig = {
  schema: 2,
  accounts: [],
  tasks: [],
  sleep_gap_secs: 15,
  autostart: true,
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
}

export default function App() {
  const [cfg, setCfg] = useState<AppConfig>(DEFAULT_CFG);
  const [logs, setLogs] = useState<RunRecord[]>([]);
  const [status, setStatus] = useState<Status | null>(null);
  const [last, setLast] = useState<LastRun | null>(null);
  const [running, setRunning] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [newUser, setNewUser] = useState("");
  const [newPwd, setNewPwd] = useState("");
  const [showAdd, setShowAdd] = useState(false);
  const [showAddTask, setShowAddTask] = useState(false);
  const [view, setView] = useState<View>("plan");
  const [now, setNow] = useState(() => new Date());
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

  const loadAll = useCallback(async () => {
    try {
      setCfg(await api.getConfig());
    } catch (e) {
      notify(`读取配置失败: ${e}`);
    }
    await refreshStatus();
    await refreshLogs();
  }, [notify, refreshStatus, refreshLogs]);

  useEffect(() => {
    loadAll();
    const offStart = listen("run-start", () => setRunning(true));
    const offDone = listen("run-complete", (event) => {
      setRunning(false);
      const p = event.payload as LiveResult;
      const who = p.task_name ? `「${p.task_name}」` : "";
      notify(
        `${who}执行完成：成功 ${p.success} / 失败 ${p.failed}${
          p.message ? ` · ${p.message}` : ""
        }`
      );
      refreshStatus();
      refreshLogs();
    });
    return () => {
      offStart.then((f) => f());
      offDone.then((f) => f());
    };
  }, [loadAll, notify, refreshStatus, refreshLogs]);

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

  function patchTask(id: string, patch: Partial<TaskConfig>) {
    setCfg((prev) => ({
      ...prev,
      tasks: prev.tasks.map((t) => (t.id === id ? { ...t, ...patch } : t)),
    }));
  }

  function patchSchedule(id: string, patch: Partial<Schedule>) {
    setCfg((prev) => ({
      ...prev,
      tasks: prev.tasks.map((t) =>
        t.id === id ? { ...t, schedule: { ...t.schedule, ...patch } } : t
      ),
    }));
  }

  function commitCfg() {
    // 用函数式读取最新状态：onBlur 与 onChange 可能在同一帧内连续触发
    setCfg((cur) => {
      persist(cur);
      return cur;
    });
  }

  function updateAccount(user: string, patch: Partial<Account>) {
    setCfg((prev) => ({
      ...prev,
      accounts: prev.accounts.map((a) => (a.user === user ? { ...a, ...patch } : a)),
    }));
  }

  /** 密码单向下行：输入新值才提交，空值表示不修改 */
  async function savePassword(user: string) {
    const acc = cfg.accounts.find((a) => a.user === user);
    if (!acc || !acc.password) return;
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

  /** 待确认删除的任务 id。删除会连同三个时间点一起丢，误点一次就没了。 */
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);

  async function removeTask(t: TaskConfig) {
    // 两段式：第一次点只是进入待确认，第二次才真删。比 window.confirm 温和，
    // 也不会像原生弹窗那样在 Tauri 里阻塞主线程。
    if (confirmRemove !== t.id) {
      setConfirmRemove(t.id);
      notify(`再点一次「删除」以确认移除「${t.name}」`);
      return;
    }
    setConfirmRemove(null);
    try {
      await api.removeTask(t.id);
      await loadAll();
      notify(`已删除「${t.name}」`);
    } catch (e) {
      notify(`删除失败: ${e}`);
    }
  }

  async function runTask(t: TaskConfig) {
    if (running) return;
    setRunning(true);
    try {
      await api.runTask(t.id);
    } catch (e) {
      setRunning(false);
      notify(`触发失败: ${e}`);
    }
  }

  async function doRunAll() {
    if (running) return;
    setRunning(true);
    try {
      await api.runNow();
    } catch (e) {
      setRunning(false);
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
  const statusOf = useMemo(() => {
    const m = new Map<string, Status["tasks"][number]>();
    for (const t of status?.tasks ?? []) m.set(t.task_id, t);
    return m;
  }, [status]);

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
          <section id="view-plan" hidden={view !== "plan"} aria-labelledby="plan-heading">
            <div className="page-head">
              <h1 id="plan-heading">任务计划</h1>
              <div className="page-actions">
                {/* 「新建任务」是这一页真正的高频动作，主视觉给它；
                    「全部执行一次」是低频批量操作，降为次级按钮。 */}
                <button
                  className="btn btn-primary"
                  aria-expanded={showAddTask}
                  onClick={() => setShowAddTask((value) => !value)}
                >
                  {showAddTask ? <X size={16} aria-hidden="true" /> : <Plus size={16} aria-hidden="true" />}
                  {showAddTask ? "取消新建" : "新建任务"}
                </button>
                <button
                  className="btn btn-ghost"
                  onClick={doRunAll}
                  disabled={running || enabledAccounts === 0 || enabledTasks.length === 0}
                  title={enabledAccounts === 0 ? "先添加并启用账号" : undefined}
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
                {showAddTask && (
                  <div className="task-kind-form">
                    <span>任务类型</span>
                    {(Object.keys(KIND_LABEL) as TaskKind[]).map((kind) => (
                      <button key={kind} className="btn btn-ghost" onClick={() => addTask(kind)}>
                        {KIND_LABEL[kind]}
                      </button>
                    ))}
                  </div>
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
                    onChange={(patch) => patchTask(task.id, patch)}
                    onCommit={commitCfg}
                    onChangeSchedule={(patch) => patchSchedule(task.id, patch)}
                    onRun={() => runTask(task)}
                    onRemove={() => removeTask(task)}
                    removeArmed={confirmRemove === task.id}
                    onNotify={notify}
                  />
                ))}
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
              {logs.map((record) => (
                <article className="log-item" key={record.id}>
                  <header className="log-head">
                    <span className={`log-status ${record.failed === 0 ? "ok" : "warn"}`}>
                      {record.failed === 0 ? "成功" : record.success === 0 ? "失败" : "部分失败"}
                    </span>
                    <h2>{record.task_name || "刷步"}</h2>
                    <span className="muted">{record.trigger} · {record.time}</span>
                    <span className="log-count" title="成功账号数 / 总账号数">{record.success}/{record.results.length}</span>
                  </header>
                  {record.results.map((result, index) => (
                    <div className="log-row" key={index}>
                      {result.success ? <Check size={15} className="ok" aria-label="成功" /> : <CircleAlert size={15} className="warn" aria-label="失败" />}
                      <span className="log-user">{result.user}</span>
                      <span className="log-msg">{result.message}</span>
                      {result.from_cache && <span className="tag">缓存</span>}
                    </div>
                  ))}
                </article>
              ))}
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
                    onChange={(e) =>
                      setCfg({
                        ...cfg,
                        sleep_gap_secs: Number(e.target.value === "" ? cfg.sleep_gap_secs : e.target.value) || 0,
                      })
                    }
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