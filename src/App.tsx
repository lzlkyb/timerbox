import { useCallback, useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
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

  // 有未提交的账号表单时告诉后端：关窗要「隐藏」而不是「销毁」。
  // 销毁能省下整个 WebView2 进程组（约 90MB），但会丢掉 DOM 状态 ——
  // 用户刚敲的邮箱和密码只在 React state 里，后端一无所知，丢了没法找回。
  // 必须带 showAdd：表单收起后内容虽然还留在 state 里，但用户已经看不见它，
  // 不该再为了这份「看不见的草稿」一直不释放内存。
  // 失败静默：后端未就绪时最坏退化成「关窗就销毁」，与改造前行为一致。
  useEffect(() => {
    const pending = showAdd && (newUser.trim() !== "" || newPwd !== "");
    api.setWindowDirty(pending).catch(() => {});
  }, [showAdd, newUser, newPwd]);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => setToast(null), 3200);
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

  // 倒计时文本要随时间前进，否则「2小时30分后」会一直停在原处
  useEffect(() => {
    const id = window.setInterval(() => {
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

  function commitAccountEdit() {
    commitCfg();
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

  async function removeTask(t: TaskConfig) {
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
        <div className="brand">
          <span className="brand-mark">T</span>
          <div>
            <h1>TimerBox</h1>
            <p>本地定时任务 · 目前支持刷步</p>
          </div>
        </div>
        <div className="status-chips">
          <span className="chip chip-cyan" title="全部任务里最近的一次执行">
            <span className="dot" /> 下次 {status?.next_run ?? "计算中…"}
          </span>
          <span className="chip">{enabledTasks.length} 个任务 · {enabledAccounts} 个账号</span>
          <button
            className="btn btn-ghost btn-tiny"
            title="用记事本打开日志文件，便于反馈问题时附上"
            onClick={() => api.openLogFile().catch((e) => notify(`打开日志失败: ${e}`))}
          >
            日志
          </button>
          <div className="theme-switch" role="group" aria-label="界面主题">
            {THEME_MODES.map((m) => (
              <button
                key={m}
                aria-pressed={mode === m}
                title={MODE_HINT[m]}
                onClick={() => setMode(m)}
              >
                {MODE_LABEL[m]}
              </button>
            ))}
          </div>
        </div>
      </header>

      <section className="hero">
        <div className="hero-info">
          <div className="hero-label">最近一次执行</div>
          {last ? (
            <div className="hero-value">
              <span className={last.failed === 0 ? "ok" : "warn"}>
                成功 {last.success} / 失败 {last.failed}
              </span>
              <span className="muted">
                {" "}· {last.task_name || "刷步"} · {last.trigger} · {last.time}
              </span>
            </div>
          ) : (
            <div className="hero-value muted">尚未执行过</div>
          )}
        </div>
        <button
          className="btn btn-primary"
          onClick={doRunAll}
          disabled={running || enabledAccounts === 0 || enabledTasks.length === 0}
        >
          {running ? (
            <>
              <span className="spinner" /> 执行中…
            </>
          ) : (
            "全部执行一次"
          )}
        </button>
      </section>

      <div className="grid">
        <section className="card">
          <div className="card-head">
            <h2>任务</h2>
            <button className="btn btn-ghost" onClick={() => setShowAddTask((v) => !v)}>
              {showAddTask ? "取消" : "+ 添加"}
            </button>
          </div>

          {showAddTask && (
            <div className="add-form">
              <div className="kind-picker">
                {(Object.keys(KIND_LABEL) as TaskKind[]).map((k) => (
                  <button key={k} className="btn btn-ghost" onClick={() => addTask(k)}>
                    {KIND_LABEL[k]}
                  </button>
                ))}
              </div>
              <p className="hint">签到等更多任务类型会在后续版本加入。</p>
            </div>
          )}

          <div className="task-list">
            {cfg.tasks.length === 0 && (
              <div className="empty">还没有任务，点「+ 添加」开始。</div>
            )}
            {cfg.tasks.map((t) => (
              <TaskCard
                key={t.id}
                task={t}
                status={statusOf.get(t.id)}
                running={running}
                accountCount={enabledAccounts}
                onChange={(patch) => patchTask(t.id, patch)}
                onCommit={commitCfg}
                onChangeSchedule={(patch) => patchSchedule(t.id, patch)}
                onRun={() => runTask(t)}
                onRemove={() => removeTask(t)}
                onNotify={notify}
              />
            ))}
          </div>

          <div className="toggle-row">
            <label className="switch">
              <input
                type="checkbox"
                checked={cfg.autostart}
                onChange={(e) => toggleAutostart(e.target.checked)}
              />
              <span className="track" />
            </label>
            <span>开机自启动（重启后定时才会继续）</span>
          </div>

          <label className="field">
            <span>任务内账号间隔（秒）· 降低 429 概率</span>
            <input
              type="number"
              min={0}
              max={GAP_LIMIT}
              value={cfg.sleep_gap_secs}
              onBlur={commitAccountEdit}
              onChange={(e) =>
                setCfg({
                  ...cfg,
                  sleep_gap_secs: Number(e.target.value === "" ? cfg.sleep_gap_secs : e.target.value) || 0,
                })
              }
            />
          </label>
        </section>

        <section className="card">
          <div className="card-head">
            <h2>账号</h2>
            <button className="btn btn-ghost" onClick={() => setShowAdd((v) => !v)}>
              {showAdd ? "取消" : "+ 添加"}
            </button>
          </div>

          {showAdd && (
            <div className="add-form">
              <input
                placeholder="邮箱或手机号"
                value={newUser}
                onChange={(e) => setNewUser(e.target.value)}
              />
              <input
                type="password"
                placeholder="Zepp Life 密码"
                value={newPwd}
                onChange={(e) => setNewPwd(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && addAccount()}
              />
              <button className="btn btn-primary" onClick={addAccount}>
                保存
              </button>
            </div>
          )}

          <div className="account-list">
            {cfg.accounts.length === 0 && (
              <div className="empty">还没有账号，点「+ 添加」开始。</div>
            )}
            {cfg.accounts.map((a) => (
              <div className={`account ${a.enabled ? "" : "disabled"}`} key={a.user}>
                <label className="switch">
                  <input
                    type="checkbox"
                    checked={a.enabled}
                    onChange={(e) => toggleAccount(a.user, e.target.checked)}
                  />
                  <span className="track" />
                </label>
                <div className="account-main">
                  <div className="account-user">{maskUser(a.user)}</div>
                  <input
                    className="inline-pwd"
                    type="password"
                    value={a.password}
                    placeholder="密码已保存"
                    title="密码加密落盘且不回显；输入新值可覆盖"
                    onChange={(e) => updateAccount(a.user, { password: e.target.value })}
                    onBlur={() => savePassword(a.user)}
                  />
                </div>
                <button
                  className="icon-btn"
                  title="移除账号"
                  onClick={() => removeAccount(a.user)}
                >
                  ×
                </button>
              </div>
            ))}
          </div>
          <p className="hint">
            账号需在 Zepp Life 中绑定微信/支付宝，否则脚本成功但步数不同步。
            删除账号会同时清掉它的登录 token 缓存。
          </p>
        </section>
      </div>

      <section className="card">
        <div className="card-head">
          <h2>执行日志</h2>
          <button className="btn btn-ghost" onClick={doClearLogs}>
            清空
          </button>
        </div>
        <div className="log-list">
          {logs.length === 0 && <div className="empty">暂无记录。</div>}
          {logs.map((rec) => (
            <div className="log-item" key={rec.id}>
              <div className="log-head">
                <span className={rec.failed === 0 ? "ok" : "warn"}>
                  {rec.failed === 0 ? "成功" : "部分失败"}
                </span>
                {/* 旧日志没有 task_name，显示为空时退回「刷步」，不显示空白 */}
                <span className="log-task">{rec.task_name || "刷步"}</span>
                <span className="muted">
                  {rec.trigger} · {rec.time}
                </span>
                <span className="log-count">
                  {rec.success}/{rec.results.length}
                </span>
              </div>
              {rec.results.map((r, i) => (
                <div className="log-row" key={i}>
                  <span className={r.success ? "ok" : "warn"}>{r.success ? "✓" : "✗"}</span>
                  <span className="log-user">{r.user}</span>
                  <span className="log-msg">{r.message}</span>
                  {r.from_cache && <span className="tag">缓存</span>}
                </div>
              ))}
            </div>
          ))}
        </div>
      </section>

      <UpdatePanel update={update} />

      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}