import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  api,
  maskUser,
  type Account,
  type AccountResult,
  type AppConfig,
  type LastRun,
  type RunRecord,
} from "./api";
import "./App.css";

const DEFAULT_CFG: AppConfig = {
  accounts: [],
  min_step: 18000,
  max_step: 25000,
  run_times: ["08:30", "12:39", "22:49"],
  sleep_gap_secs: 15,
  verify: true,
  autostart: true,
  jitter_mins: 10,
  weekdays: [0, 1, 2, 3, 4, 5, 6],
};

const STEP_LIMIT = 100_000;
const GAP_LIMIT = 3600;
const JITTER_LIMIT = 30;
const TIME_RE = /^([01]?\d|2[0-3]):[0-5]\d$/;
const WEEK_LABELS = ["日", "一", "二", "三", "四", "五", "六"];

/** 保存前统一规范化：区间顺序、数值范围。与后端 config::sanitize 保持一致。 */
function normalizeConfig(input: AppConfig): AppConfig {
  const clampStep = (v: number) => {
    const n = Number.isFinite(v) ? Math.round(v) : 0;
    return Math.max(0, Math.min(STEP_LIMIT, n));
  };
  const a = clampStep(input.min_step);
  const b = clampStep(input.max_step);
  const gap = Number.isFinite(input.sleep_gap_secs)
    ? Math.round(input.sleep_gap_secs)
    : 0;
  const jitter = Number.isFinite(input.jitter_mins)
    ? Math.round(input.jitter_mins)
    : 0;
  const days = Array.from(
    new Set((input.weekdays ?? []).filter((d) => d >= 0 && d <= 6))
  ).sort((x, y) => x - y);
  return {
    ...input,
    min_step: Math.min(a, b),
    max_step: Math.max(a, b),
    sleep_gap_secs: Math.max(0, Math.min(GAP_LIMIT, gap)),
    jitter_mins: Math.max(0, Math.min(JITTER_LIMIT, jitter)),
    // 一天都不选等于永不执行，退回每天——与后端 sanitize 口径一致
    weekdays: days.length > 0 ? days : [0, 1, 2, 3, 4, 5, 6],
  };
}

interface LiveResult {
  trigger: string;
  success: number;
  failed: number;
  results: AccountResult[];
  message?: string;
}

export default function App() {
  const [cfg, setCfg] = useState<AppConfig>(DEFAULT_CFG);
  const [logs, setLogs] = useState<RunRecord[]>([]);
  const [nextRun, setNextRun] = useState("计算中…");
  const [last, setLast] = useState<LastRun | null>(null);
  const [running, setRunning] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [newUser, setNewUser] = useState("");
  const [newPwd, setNewPwd] = useState("");
  const [showAdd, setShowAdd] = useState(false);
  const [draftTimes, setDraftTimes] = useState("08:30, 12:39, 22:49");
  const [intervalHours, setIntervalHours] = useState(4);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => setToast(null), 3200);
  }, []);

  const refreshStatus = useCallback(async () => {
    try {
      const s = await api.getStatus();
      setNextRun(s.next_run);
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
      const c = await api.getConfig();
      setCfg(c);
      setDraftTimes(c.run_times.join(", "));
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
      notify(
        `执行完成：成功 ${p.success} / 失败 ${p.failed}${p.message ? ` · ${p.message}` : ""}`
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

  // 保存配置（改动即存，时间点用草稿）
  async function persist(next: AppConfig) {
    const safe = normalizeConfig(next);
    setCfg(safe);
    try {
      await api.saveConfig(safe);
      await refreshStatus();
    } catch (e) {
      notify(`保存失败: ${e}`);
      // 后端拒绝时把界面回滚到磁盘上的真实状态，避免显示与实际不一致
      await loadAll();
    }
  }

  function updateAccount(user: string, patch: Partial<Account>) {
    const next = {
      ...cfg,
      accounts: cfg.accounts.map((a) => (a.user === user ? { ...a, ...patch } : a)),
    };
    setCfg(next);
  }

  function commitAccountEdit() {
    persist(cfg);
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

  /** 输入框读数：清空或非法时保留原值，避免存入 NaN / 0 */
  function readNumber(raw: string, fallback: number): number {
    // Number("") 是 0 而不是 NaN，直接判断会让「清空输入框」变成「设为 0」
    if (raw.trim() === "") return fallback;
    const v = Number(raw);
    return Number.isFinite(v) ? v : fallback;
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

  function commitTimes() {
    const raw = draftTimes
      .split(/[,，\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const bad = raw.filter((t) => !TIME_RE.test(t));
    if (bad.length > 0) {
      notify(`时间格式不对：${bad.join("、")}（要用 HH:MM，例如 08:30）`);
      return;
    }
    const times = Array.from(new Set(raw.map((t) => t.padStart(5, "0")))).sort();
    setDraftTimes(times.join(", "));
    persist({ ...cfg, run_times: times });
    notify(
      times.length > 0
        ? `执行时间已更新为 ${times.join(" / ")}`
        : "已清空执行时间，不会自动执行"
    );
  }

  async function doRun() {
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

  /** 星期多选：至少留一天，否则定时永远不会触发 */
  async function toggleWeekday(d: number) {
    const has = cfg.weekdays.includes(d);
    const next = has
      ? cfg.weekdays.filter((x) => x !== d)
      : [...cfg.weekdays, d].sort((a, b) => a - b);
    if (next.length === 0) {
      notify("至少要选一天，否则不会自动执行");
      return;
    }
    await persist({ ...cfg, weekdays: next });
  }

  /** 按「每 N 小时」把 08:00–22:00 铺成时间点，省得手打一串 */
  async function fillInterval() {
    const step = intervalHours * 60;
    const out: string[] = [];
    for (let m = 8 * 60; m <= 22 * 60; m += step) {
      out.push(
        `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`
      );
    }
    setDraftTimes(out.join(", "));
    await persist({ ...cfg, run_times: out });
    notify(`已按每 ${intervalHours} 小时填充 ${out.length} 个时间点`);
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

  const enabledCount = cfg.accounts.filter((a) => a.enabled).length;

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <span className="brand-mark">S</span>
          <div>
            <h1>stepbot</h1>
            <p>本地 Zepp Life 自动刷步</p>
          </div>
        </div>
        <div className="status-chips">
          <span className="chip chip-cyan" title="下次自动执行">
            <span className="dot" /> 下次 {nextRun}
          </span>
          <span className="chip">
            {enabledCount} 个账号启用
          </span>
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
              <span className="muted"> · {last.trigger} · {last.time}</span>
            </div>
          ) : (
            <div className="hero-value muted">尚未执行过</div>
          )}
        </div>
        <button className="btn btn-primary" onClick={doRun} disabled={running || enabledCount === 0}>
          {running ? <><span className="spinner" /> 执行中…</> : "立即刷一次"}
        </button>
      </section>

      <div className="grid">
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
              <button className="btn btn-primary" onClick={addAccount}>保存</button>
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
                <button className="icon-btn" title="移除账号" onClick={() => removeAccount(a.user)}>
                  ×
                </button>
              </div>
            ))}
          </div>
          <p className="hint">账号需在 Zepp Life 中绑定微信/支付宝，否则脚本成功但步数不同步。</p>
        </section>

        <section className="card">
          <div className="card-head"><h2>执行设置</h2></div>

          <label className="field">
            <span>每日执行时间（北京时间，逗号分隔）</span>
            <div className="field-row">
              <input value={draftTimes} onChange={(e) => setDraftTimes(e.target.value)} />
              <button className="btn btn-ghost" onClick={commitTimes}>应用</button>
            </div>
          </label>

          <div className="field">
            <span>生效星期</span>
            <div className="week-row">
              {WEEK_LABELS.map((label, d) => (
                <button
                  key={d}
                  className={`week-pill ${cfg.weekdays.includes(d) ? "on" : ""}`}
                  onClick={() => toggleWeekday(d)}
                  title={`周${label}`}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <div className="field">
            <span>按间隔快速填充</span>
            <div className="field-row">
              <select
                value={intervalHours}
                onChange={(e) => setIntervalHours(Number(e.target.value))}
              >
                {[2, 3, 4, 6].map((h) => (
                  <option key={h} value={h}>每 {h} 小时</option>
                ))}
              </select>
              <button className="btn btn-ghost" onClick={fillInterval}>填充 08:00–22:00</button>
            </div>
          </div>

          <div className="field-grid">
            <label className="field">
              <span>定时抖动（分钟，0=准点）</span>
              <input
                type="number"
                min={0}
                max={JITTER_LIMIT}
                value={cfg.jitter_mins}
                onBlur={commitAccountEdit}
                onChange={(e) =>
                  setCfg({
                    ...cfg,
                    jitter_mins: readNumber(e.target.value, cfg.jitter_mins),
                  })
                }
              />
            </label>
            <label className="field">
              <span>账号间隔（秒）· 降低 429 概率</span>
              <input
                type="number"
                value={cfg.sleep_gap_secs}
                onBlur={commitAccountEdit}
                onChange={(e) =>
                  setCfg({
                    ...cfg,
                    sleep_gap_secs: readNumber(e.target.value, cfg.sleep_gap_secs),
                  })
                }
              />
            </label>
          </div>

          <div className="field-grid">
            <label className="field">
              <span>最小步数</span>
              <input
                type="number"
                value={cfg.min_step}
                onBlur={commitAccountEdit}
                onChange={(e) =>
                  setCfg({ ...cfg, min_step: readNumber(e.target.value, cfg.min_step) })
                }
              />
            </label>
            <label className="field">
              <span>最大步数</span>
              <input
                type="number"
                value={cfg.max_step}
                onBlur={commitAccountEdit}
                onChange={(e) =>
                  setCfg({ ...cfg, max_step: readNumber(e.target.value, cfg.max_step) })
                }
              />
            </label>
          </div>

          <div className="toggle-row">
            <label className="switch">
              <input
                type="checkbox"
                checked={cfg.verify}
                onChange={(e) => persist({ ...cfg, verify: e.target.checked })}
              />
              <span className="track" />
            </label>
            <span>写入后回读校验（推荐开启）</span>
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

          <p className="hint">
            步数按时辰放缩（下限 0.6 倍，保证全天过 1w），22 点后满值。
            错过执行点（关机/休眠）后启动会补跑一次；整轮失败按 30 / 60 分钟各重试一次。
          </p>
        </section>
      </div>

      <section className="card">
        <div className="card-head">
          <h2>执行日志</h2>
          <button className="btn btn-ghost" onClick={doClearLogs}>清空</button>
        </div>
        <div className="log-list">
          {logs.length === 0 && <div className="empty">暂无记录。</div>}
          {logs.map((rec) => (
            <div className="log-item" key={rec.id}>
              <div className="log-head">
                <span className={rec.failed === 0 ? "ok" : "warn"}>
                  {rec.failed === 0 ? "成功" : "部分失败"}
                </span>
                <span className="muted">{rec.trigger} · {rec.time}</span>
                <span className="log-count">{rec.success}/{rec.results.length}</span>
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

      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}
