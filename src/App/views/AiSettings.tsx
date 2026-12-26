import { useEffect, useRef, useState } from "react";
import { api, type AgentSettingsPatch, type AgentSettingsView } from "../../api";
import { Boxes, ChevronRight, History, KeyRound, ListChecks, ShieldCheck, Sparkles, Timer } from "lucide-react";
import SettingRow from "./SettingRow";
import ConfirmDialog from "../../ConfirmDialog";
import { isMacRuntime } from "../macWindow";
import { clearSafeHistory, loadSafeHistory, subscribeLocalAgentStorage, type SafeHistoryEntry } from "../../agent/localPreferences";

const TIMEOUTS = [15, 30, 60, 120];
const historyTools: Record<SafeHistoryEntry["tool"], string> = {
  "task.create": "创建任务", "task.create_checkin": "创建签到任务", "task.update": "修改任务", "task.delete": "删除任务",
  "task.duplicate": "复制任务", "task.run": "执行任务", "task.run_batch": "批量执行", "task.set_execution_target": "切换执行位置",
  "account.set_enabled": "更改账号状态", "cloud.sync": "同步任务", "cloud.retry_credentials": "重新上传凭据", "cloud.trigger": "云端执行",
  "settings.update": "修改设置", "credential.check": "检查凭据", "credential.reauthorize": "重新授权", "account.check": "检查账号",
  "config.read": "读取设置", other: "其他操作",
};
const historyResults = { success: "成功", failure: "失败", cancelled: "已取消", blocked: "已阻止" };

type Message = { kind: "success" | "error"; text: string; area?: "endpoint" | "key" };

/**
 * 状态徽标。能用上模型不等于连得上：保存设置后先说「未测试」，测试通过才说
 * 「已连接」——否则密钥填错了，徽标也一直写着已连接。
 */
function statusOf(view: AgentSettingsView, connected: boolean): { text: string; ok: boolean } {
  if (view.mode !== "model") return { text: "仅本地规则", ok: false };
  if (view.source === "cloud") {
    return { text: connected ? "官方 AI 服务 · 已连接" : "官方 AI 服务 · 未测试", ok: true };
  }
  return { text: connected ? "已连接模型" : "已配置模型 · 未测试", ok: true };
}

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * AI 管家（盒仔玥玥）的模型设置：官方服务、自己的密钥、连接测试和发送范围。
 * 密钥只进不出：保存后输入框清空，界面只知道「配置过没有」。
 */
export default function AiSettings({ active, focusSignal = 0, aiDailyLimit }: { active: boolean; focusSignal?: number; aiDailyLimit?: number }) {
  const panelRef = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<AgentSettingsView | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [key, setKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [message, setMessage] = useState<Message | null>(null);
  /** 正在进行的那种操作：保存设置、保存密钥，还是测试模型 */
  const [busy, setBusy] = useState<"" | "save" | "test">("");
  /** 这次配置测试通过了吗。改了设置或密钥就要重新测 */
  const [connected, setConnected] = useState(false);
  const [audit, setAudit] = useState<Array<{ time: string; event: string; tool: string; risk: string; summary: string }>>([]);
  const [auditOpen, setAuditOpen] = useState(false);
  const [auditBusy, setAuditBusy] = useState(false);
  const [auditError, setAuditError] = useState("");
  const [confirmClear, setConfirmClear] = useState<"history" | "key" | null>(null);
  const [safeHistory, setSafeHistory] = useState<SafeHistoryEntry[]>(loadSafeHistory);
  useEffect(() => subscribeLocalAgentStorage(() => setSafeHistory(loadSafeHistory())), []);

  const endpointChanged = !!view && (baseUrl !== view.baseUrl || model !== view.model);

  function apply(next: AgentSettingsView) {
    setView(next);
    // 切换发送权限、测试连接等操作也会返回完整设置，不能覆盖未提交的地址和模型名。
    if (endpointChanged && next.baseUrl === view?.baseUrl && next.model === view.model && next.preset === view.preset) return;
    setBaseUrl(next.baseUrl);
    setModel(next.model);
  }

  useEffect(() => {
    // 第一次进设置页时读一次；之后的修改都由下面的操作带回最新值
    if (!active || loaded) return;
    setLoaded(true);
    api.agentGetSettings().then(apply, (error: unknown) =>
      setMessage({ kind: "error", text: `读取 AI 设置失败：${errorText(error)}` }));
  }, [active, loaded]);

  // 会话面板里点了「模型设置」：把 AI 管家分区滚到眼前，键盘焦点也落过去
  useEffect(() => {
    if (!focusSignal) return;
    const frame = requestAnimationFrame(() => {
      panelRef.current?.scrollIntoView?.({ block: "start" });
      panelRef.current?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [focusSignal]);

  // 编辑中的密钥和服务地址只存在内存里，关窗时保留草稿。
  useEffect(() => {
    api.setWindowDirty(key !== "" || endpointChanged).catch(() => {});
    return () => { api.setWindowDirty(false).catch(() => {}); };
  }, [key, endpointChanged]);

  /** 做一项会改设置的操作，带回最新的设置。失败时把原因显示出来，返回 false。 */
  async function save(work: () => Promise<AgentSettingsView>, area?: Message["area"]): Promise<boolean> {
    setBusy("save");
    setMessage(null);
    try {
      apply(await work());
      // 设置变了，之前测通的结果不算数
      setConnected(false);
      return true;
    } catch (error) {
      setMessage({ kind: "error", text: errorText(error), area });
      return false;
    } finally {
      setBusy("");
    }
  }

  function update(patch: AgentSettingsPatch) {
    void save(() => api.agentUpdateSettings(patch));
  }

  async function loadAudit() {
    setAuditBusy(true);
    setAuditError("");
    try {
      setAudit(await api.agentAuditList(20));
      setAuditOpen(true);
    } catch (error) {
      setAuditError("读取 AI 操作记录失败，请重试。" + errorText(error));
    } finally {
      setAuditBusy(false);
    }
  }

  function saveKey() {
    if (!key.trim()) return;
    const written = key;
    void save(() => api.agentSetApiKey(written), "key").then((ok) => {
      if (!ok) return;
      // 保存成功才清空：失败时用户粘贴的内容还在，改一改就能重试
      setKey("");
      setMessage({ kind: "success", text: "密钥已保存到系统凭据。", area: "key" });
    });
  }

  async function test() {
    setBusy("test");
    setMessage(null);
    try {
      const result = await api.agentTestConnection();
      setConnected(result.ok);
      const facts = [
        result.latencyMs != null ? `${result.latencyMs} 毫秒` : "",
        result.model ? `模型 ${result.model}` : "",
        result.toolMode === "json" ? "JSON 模式" : "",
      ].filter(Boolean).join(" · ");
      setMessage({
        kind: result.ok ? "success" : "error",
        text: result.ok && facts ? `${result.message} ${facts}` : result.message,
      });
    } catch (error) {
      setConnected(false);
      setMessage({ kind: "error", text: errorText(error) });
    }
    // 测试可能改判了工具调用形态，重新读一次设置。不走 save()：那会清掉刚显示的结果
    try {
      apply(await api.agentGetSettings());
    } catch {
      // 结果已经给用户看了，设置读不到就算了
    }
    setBusy("");
  }

  const status = view ? statusOf(view, connected) : null;
  const feedback = message && <p className={"cloud-msg cloud-msg-" + message.kind} role={message.kind === "error" ? "alert" : "status"}>
    {message.text}
  </p>;

  const limit = aiDailyLimit || view?.cloud?.dailyLimit || 0;
  const official = view?.mode === "model" && view.source === "cloud" && view.cloud;
  return (
    <div ref={panelRef} tabIndex={-1} className="ai-panel" aria-labelledby="ai-heading">
      <h2 id="ai-heading">模型服务</h2>
      <div className="panel settings-list cloud-panel">
        <SettingRow name="service" icon={Sparkles} title="当前服务"
          hint={official ? official.model + (limit ? " · 每天最多 " + limit + " 次" : " · 每天次数不限") : view?.reason || view?.model}>
          <span className={"cloud-badge" + (connected && status?.ok ? " ok" : "")} role="status">
            {status?.text ?? (message ? "读取失败" : "正在读取…")}
          </span>
          {view && <button className="btn btn-ghost btn-sm" disabled={!!busy || view.mode !== "model"} onClick={() => void test()}>
            {busy === "test" ? "测试中…" : "测试模型"}
          </button>}
          {!view && message && <button className="btn btn-ghost btn-sm" onClick={() => { setMessage(null); setLoaded(false); }}>重新读取</button>}
        </SettingRow>
        {!message?.area && feedback}
        {view && <>
          <SettingRow name="send" icon={ShieldCheck} title="允许发送任务描述" htmlFor="ai-allow-send"
            hint="向模型发送对话、脱敏的账号别名和时间表。关闭后仅用本地规则。">
            <span className="switch">
              <input
                id="ai-allow-send"
                type="checkbox"
                role="switch"
                aria-describedby="ai-allow-send-hint"
                checked={view.allowSend}
                disabled={!!busy}
                onChange={(event) => update({ allowSend: event.target.checked })}
              />
              <span className="track" />
            </span>
          </SettingRow>
          <details>
            <summary><ChevronRight size={16} />自定义模型与密钥<small>{view.hasApiKey ? "已配置" : "可选"}</small></summary>
            <SettingRow name="model" icon={Boxes} title="模型服务" htmlFor="ai-preset" hint="仅在使用自己的密钥时生效。支持兼容 OpenAI 的服务和本机模型。">
              <select
                id="ai-preset"
                className="ai-select"
                aria-describedby="ai-preset-hint"
                value={view.preset}
                disabled={!!busy}
                onChange={(event) => update({ preset: event.target.value })}
              >
                <option value="agnes">Agnes AI</option>
                <option value="custom">自定义</option>
              </select>
            </SettingRow>
            {view.preset === "custom" && (
              <div className="setting-row ai-endpoint-row" onChange={() => {
                if (message?.area === "endpoint") setMessage(null);
              }}>
                <div className="cloud-input ai-endpoint">
                  <label htmlFor="ai-base-url">模型服务地址</label>
                  <input
                    id="ai-base-url"
                    aria-describedby="ai-endpoint-hint"
                    value={baseUrl}
                    placeholder="https://api.example.com/v1"
                    spellCheck={false}
                    disabled={!!busy}
                    onChange={(event) => setBaseUrl(event.target.value)}
                  />
                  <label htmlFor="ai-model">模型名称</label>
                  <input
                    id="ai-model"
                    value={model}
                    placeholder="模型名称"
                    disabled={!!busy}
                    onChange={(event) => setModel(event.target.value)}
                  />
                  <button
                    className="btn btn-ghost btn-sm"
                    disabled={!!busy || !endpointChanged}
                    aria-label="保存服务地址与模型"
                    onClick={() => void save(() => api.agentUpdateSettings({ baseUrl, model }), "endpoint").then(ok => {
                      if (ok) setMessage({ kind: "success", text: "服务地址和模型名称已保存。", area: "endpoint" });
                    })}
                  >
                    保存配置
                  </button>
                  <p id="ai-endpoint-hint">服务地址通常以 /v1 结尾。请使用 HTTPS，本机地址也可用 HTTP。</p>
                </div>
              </div>
            )}
            {message?.area === "endpoint" && feedback}

            <SettingRow name="key" icon={KeyRound} title="API Key" htmlFor="ai-key"
              hint={<>{view.hasApiKey ? "已配置，输入新密钥可更换。" : "自备密钥优先。"}仅存于{isMacRuntime() ? " macOS 钥匙串" : " Windows 系统凭据"}。</>}>
              <div className="cloud-input ai-key">
                <input
                  id="ai-key"
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  aria-describedby="ai-key-hint"
                  value={key}
                  placeholder={view.hasApiKey ? "••••••••" : "粘贴 API Key"}
                  disabled={!!busy}
                  onChange={(event) => {
                    setKey(event.target.value);
                    if (message?.area === "key") setMessage(null);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && key.trim()) {
                      event.preventDefault();
                      saveKey();
                    }
                  }}
                />
                <button className="btn" aria-label={view.hasApiKey ? "更换密钥" : "保存密钥"} disabled={!!busy || !key.trim()} onClick={saveKey}>
                  {view.hasApiKey ? "更换" : "保存"}
                </button>
                {view.hasApiKey && (
                  <button
                    className="btn btn-ghost"
                    disabled={!!busy}
                    onClick={() => setConfirmClear("key")}
                  >
                    清除
                  </button>
                )}
              </div>
            </SettingRow>
            {message?.area === "key" && feedback}
          </details>
          <details>
            <summary><ChevronRight size={16} />等待时间与数据说明</summary>
            <SettingRow name="timeout" icon={Timer} title="模型超时" htmlFor="ai-timeout" hint="超时后改用本地规则。">
              <select
                id="ai-timeout"
                className="ai-select"
                value={view.timeoutSecs}
                disabled={!!busy}
                onChange={(event) => update({ timeoutSecs: Number(event.target.value) })}
              >
                {TIMEOUTS.map((seconds) => (
                  <option key={seconds} value={seconds}>{seconds} 秒</option>
                ))}
              </select>
            </SettingRow>
            <p className="cloud-note">连接云端账号后默认可用，不需要自己配置。官方服务经你的云端账号转发给模型服务，云端只在内存中转发，不保存对话内容。</p>
            {official && !!aiDailyLimit && <p className="cloud-note">次数按会员档位区分（Free 30 / Starter 80 / Plus 200 / Pro 400 / Max 800 次/日），自己填密钥不受这个次数限制。</p>}
            <p className="cloud-note">密码、令牌和完整日志不会发送给模型。所有写入都需你确认。</p>
          </details>
        </>}
      </div>
      <h2>操作记录</h2>
      <div className="panel settings-list">
        <SettingRow name="safe" icon={History} title="本机安全历史" hint="仅记录操作类别和结果，最多 100 条，保留 7 天。">
          {!safeHistory.length && <small>暂无记录</small>}
          <button className="btn btn-ghost btn-sm" disabled={!safeHistory.length} onClick={() => setConfirmClear("history")}>清除记录</button>
        </SettingRow>
        {!!safeHistory.length && <div className="ai-audit-list" aria-label="本机安全历史">
          {safeHistory.slice(-8).reverse().map((entry, index) => <div className="ai-audit-row" key={entry.at + "-" + index}>
            <span>{new Date(entry.at).toLocaleString()}</span>
            <strong>{historyTools[entry.tool]}</strong><span>{historyResults[entry.outcome]}</span>
          </div>)}
        </div>}
        <SettingRow name="history" icon={ListChecks} title="AI 操作记录" hint="仅显示操作摘要和结果。">
          <button className="btn btn-ghost btn-sm" disabled={auditBusy} aria-expanded={auditOpen}
            aria-controls={auditOpen ? "ai-recent-records" : undefined} onClick={() => auditOpen ? setAuditOpen(false) : void loadAudit()}>
            {auditBusy ? "读取中…" : auditOpen ? "收起记录" : "查看最近记录"}
          </button>
        </SettingRow>
        {auditError && <p className="cloud-msg cloud-msg-error" role="alert">{auditError}</p>}
        {auditOpen && <div className="ai-audit-list" id="ai-recent-records" role="region" aria-label="AI 操作记录">
          {audit.length === 0 ? <p>还没有 AI 发起的写操作。</p> : audit.map((entry, index) => <div className="ai-audit-row" key={`${entry.time}-${index}`}>
            <span>{entry.time}</span><strong>{entry.tool}</strong><span>{entry.event}</span><span>{entry.summary}</span>
          </div>)}
        </div>}
      </div>
      {confirmClear === "key" && <ConfirmDialog title="清除已保存的密钥？" confirmLabel="确认清除" busy={busy === "save"}
        onCancel={() => setConfirmClear(null)} onConfirm={() => {
          setConfirmClear(null);
          void save(() => api.agentClearApiKey(), "key");
        }}>
        将从系统凭据中删除密钥。若官方服务可用，将优先使用官方服务。
      </ConfirmDialog>}
      {confirmClear === "history" && <ConfirmDialog title="清除本机安全历史？" confirmLabel="确认清除" onCancel={() => setConfirmClear(null)}
        onConfirm={() => { clearSafeHistory(); setSafeHistory(loadSafeHistory()); setConfirmClear(null); }}>
        清除后无法恢复，不影响 AI 操作记录。
      </ConfirmDialog>}
    </div>
  );
}
