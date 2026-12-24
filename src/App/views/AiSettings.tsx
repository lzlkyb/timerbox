import { useEffect, useRef, useState } from "react";
import { api, type AgentSettingsPatch, type AgentSettingsView } from "../../api";
import { resetPetSpots, usePetSpots } from "../../agent/petSpots";
import { customPetPages } from "../../agent/petLayout";
import { isMacRuntime } from "../macWindow";
import { clearSafeHistory, loadSafeHistory, loadLocalPreferences, saveLocalPreferences, subscribeLocalAgentStorage, type SafeHistoryEntry } from "../../agent/localPreferences";

const TIMEOUTS = [15, 30, 60, 120];

type Message = { kind: "success" | "error"; text: string };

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
  const spots = usePetSpots();
  const customPages = customPetPages(spots);
  const [resetDone, setResetDone] = useState(false);
  const [audit, setAudit] = useState<Array<{ time: string; event: string; tool: string; risk: string; summary: string }>>([]);
  const [auditOpen, setAuditOpen] = useState(false);
  const [localPrefs, setLocalPrefs] = useState(loadLocalPreferences);
  const [safeHistory, setSafeHistory] = useState<SafeHistoryEntry[]>(loadSafeHistory);
  useEffect(() => subscribeLocalAgentStorage(() => { setLocalPrefs(loadLocalPreferences()); setSafeHistory(loadSafeHistory()); }), []);

  function apply(next: AgentSettingsView) {
    setView(next);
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

  // 输入框里有还没保存的密钥：关窗时不能销毁窗口，否则刚粘贴的内容就没了
  useEffect(() => {
    api.setWindowDirty(key !== "").catch(() => {});
    return () => { api.setWindowDirty(false).catch(() => {}); };
  }, [key]);

  /** 做一项会改设置的操作，带回最新的设置。失败时把原因显示出来，返回 false。 */
  async function save(work: () => Promise<AgentSettingsView>): Promise<boolean> {
    setBusy("save");
    setMessage(null);
    try {
      apply(await work());
      // 设置变了，之前测通的结果不算数
      setConnected(false);
      return true;
    } catch (error) {
      setMessage({ kind: "error", text: errorText(error) });
      return false;
    } finally {
      setBusy("");
    }
  }

  function update(patch: AgentSettingsPatch) {
    void save(() => api.agentUpdateSettings(patch));
  }

  async function loadAudit() {
    try {
      setAudit(await api.agentAuditList(20));
      setAuditOpen(true);
    } catch (error) {
      setMessage({ kind: "error", text: `读取 AI 操作记录失败：${errorText(error)}` });
    }
  }

  function saveKey() {
    if (!key.trim()) return;
    const written = key;
    void save(() => api.agentSetApiKey(written)).then((ok) => {
      if (!ok) return;
      // 保存成功才清空：失败时用户粘贴的内容还在，改一改就能重试
      setKey("");
      setMessage({ kind: "success", text: "密钥已保存到系统凭据。" });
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
  const endpointChanged = !!view && (baseUrl !== view.baseUrl || model !== view.model);

  return (
    <>
      <div ref={panelRef} tabIndex={-1} className="panel settings-list cloud-panel ai-panel" aria-labelledby="ai-heading">
        <div className="setting-row">
          <div>
            <strong id="ai-heading">盒仔玥玥</strong>
            <p id="ai-status-hint">
              用自然语言查任务、看记录，并在你确认后帮助创建刷步任务。
              连接云端账号后默认可用，不需要自己配置；也可以填自己的密钥，填了优先用自己的。
            </p>
            {view?.source === "cloud" && view.cloud && (
              <>
                <p>
                  正在使用官方 AI 服务：模型 {view.cloud.model}，
                  {(aiDailyLimit ?? 0) > 0
                    ? `当前会员档位每天最多 ${aiDailyLimit} 次请求`
                    : view.cloud.dailyLimit > 0
                      ? `每天最多 ${view.cloud.dailyLimit} 次请求`
                      : "每天次数不限"}。
                </p>
                {(aiDailyLimit ?? 0) > 0 && (
                  <p>次数按会员档位区分（Free 30 / Starter 80 / Plus 200 / Pro 400 / Max 800 次/日）；自己填密钥不受这个次数限制。</p>
                )}
                <p>
                  这时你的话和脱敏后的任务信息会经你的云端账号转发给模型服务；
                  云端只在内存中转发，不保存对话内容。
                </p>
              </>
            )}
            {view?.mode === "local" && view.reason ? <p role="status">{view.reason}</p> : null}
          </div>
          <span
            className={`cloud-badge ${status?.ok ? "ok" : ""}`}
            role="status"
            aria-describedby="ai-status-hint"
          >
            {status ? status.text : "正在读取…"}
          </span>
        </div>

        {view && (
          <>
            <div className="setting-row" data-setting="reminders">
              <div><strong>陪伴提醒</strong><p>玥玥只在你空闲且有待处理事项时提醒一次；不向模型发送提醒内容。</p></div>
              <label className="secondary-line">主动提醒<span className="switch"><input type="checkbox" role="switch" aria-label="开启主动提醒" checked={localPrefs.proactiveReminders} onChange={(event) => setLocalPrefs(saveLocalPreferences({ proactiveReminders: event.target.checked }))}/><span className="track" /></span></label>
            </div>
            <div className="setting-row" data-setting="quiet">
              <div><strong>免打扰时段</strong><p>本机时间内隐藏主动提醒，状态会保存在本机。</p></div>
              <div className="ai-local-schedule"><label><input type="checkbox" aria-label="开启免打扰" checked={localPrefs.doNotDisturb.enabled} onChange={(event) => setLocalPrefs(saveLocalPreferences({ doNotDisturb: { ...localPrefs.doNotDisturb, enabled: event.target.checked } }))}/> 开启</label><label>从 <select aria-label="免打扰开始时间" value={localPrefs.doNotDisturb.startHour} onChange={(event) => setLocalPrefs(saveLocalPreferences({ doNotDisturb: { ...localPrefs.doNotDisturb, startHour: Number(event.target.value) } }))}>{Array.from({ length: 24 }, (_, hour) => <option key={hour} value={hour}>{String(hour).padStart(2, "0")}:00</option>)}</select></label><label>到 <select aria-label="免打扰结束时间" value={localPrefs.doNotDisturb.endHour} onChange={(event) => setLocalPrefs(saveLocalPreferences({ doNotDisturb: { ...localPrefs.doNotDisturb, endHour: Number(event.target.value) } }))}>{Array.from({ length: 24 }, (_, hour) => <option key={hour} value={hour}>{String(hour).padStart(2, "0")}:00</option>)}</select></label></div>
            </div>
            <div className="setting-row">
              <div><strong>本机安全历史</strong><p>最多保存 100 条、保留 7 天；只记操作类别和结果，不保存原话、任务名、参数或凭据。</p></div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => setSafeHistory(clearAndReadHistory())}>清除记录</button>
            </div>
            <div className="ai-audit-list" aria-label="本机安全历史">{safeHistory.length ? safeHistory.slice(-8).reverse().map((entry, index) => <div className="ai-audit-row" key={`${entry.at}-${index}`}><span>{new Date(entry.at).toLocaleString()}</span><strong>{entry.tool}</strong><span>{entry.outcome}</span></div>) : <p>没有保留的本机安全历史。</p>}</div>
            <div className="setting-row" data-setting="history">
              <div>
                <strong>AI 操作记录</strong>
                <p>这里只显示最近的操作摘要和结果，不显示参数、密钥或账号凭据。</p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void loadAudit()}>查看最近记录</button>
            </div>
            {auditOpen && <div className="ai-audit-list" aria-label="AI 操作记录">
              {audit.length === 0 ? <p>还没有 AI 发起的写操作。</p> : audit.map((entry, index) => <div className="ai-audit-row" key={`${entry.time}-${index}`}>
                <span>{entry.time}</span><strong>{entry.tool}</strong><span>{entry.event}</span><span>{entry.summary}</span>
              </div>)}
            </div>}
            <div className="setting-row" data-setting="model">
              <div>
                <label htmlFor="ai-preset">模型服务</label>
                <p id="ai-preset-hint">
                  只在使用自己的密钥时生效。默认使用 Agnes AI，也可以换成任何兼容 OpenAI
                  接口的服务，或本机运行的模型。
                </p>
              </div>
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
            </div>

            {view.preset === "custom" && (
              <div className="setting-row">
                <div>
                  <label htmlFor="ai-base-url">服务地址与模型</label>
                  <p id="ai-endpoint-hint">地址须为 https（本机地址可用 http），通常以 /v1 结尾。</p>
                </div>
                <div className="cloud-input ai-endpoint">
                  <input
                    id="ai-base-url"
                    aria-label="模型服务地址"
                    aria-describedby="ai-endpoint-hint"
                    value={baseUrl}
                    placeholder="https://api.example.com/v1"
                    spellCheck={false}
                    disabled={!!busy}
                    onChange={(event) => setBaseUrl(event.target.value)}
                  />
                  <input
                    id="ai-model"
                    aria-label="模型名称"
                    value={model}
                    placeholder="模型名称"
                    disabled={!!busy}
                    onChange={(event) => setModel(event.target.value)}
                  />
                  <button
                    className="btn btn-ghost btn-sm"
                    disabled={!!busy || !endpointChanged}
                    onClick={() => update({ baseUrl, model })}
                  >
                    保存
                  </button>
                </div>
              </div>
            )}

            <div className="setting-row" data-setting="key">
              <div>
                <label htmlFor="ai-key">API Key</label>
                <p id="ai-key-hint">
                  {view.hasApiKey
                    ? "已配置。更换时输入新的 Key 并保存。"
                    : view.source === "cloud"
                      ? "可选。现在用的是官方服务；填了自己的密钥会优先使用它。"
                      : "可选。连接云端账号后不填也能用模型。"}
                  密钥只保存在 {isMacRuntime() ? "macOS 钥匙串" : "Windows 系统凭据"}里，不写入配置文件，也不会在这里显示。
                </p>
              </div>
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
                  onChange={(event) => setKey(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && key.trim()) {
                      event.preventDefault();
                      saveKey();
                    }
                  }}
                />
                <button className="btn" disabled={!!busy || !key.trim()} onClick={saveKey}>
                  {view.hasApiKey ? "更换" : "保存"}
                </button>
                {view.hasApiKey && (
                  <button
                    className="btn btn-ghost"
                    disabled={!!busy}
                    onClick={() => void save(() => api.agentClearApiKey())}
                  >
                    清除
                  </button>
                )}
              </div>
            </div>

            <div className="setting-row">
              <div>
                <strong>连接</strong>
                <p>按现在使用的方式（官方服务或自己的密钥）向模型发一条很短的请求，确认可以连通。</p>
              </div>
              <button className="btn btn-ghost btn-sm" disabled={!!busy || view.source === "none"} onClick={() => void test()}>
                {busy === "test" ? "测试中…" : "测试模型"}
              </button>
            </div>

            <div className="setting-row">
              <div>
                <strong>盒仔玥玥位置</strong>
                <label className="secondary-line">在其他页面悬浮显示<span className="switch">
                  <input type="checkbox" role="switch" aria-label="在其他页面悬浮显示" checked={!!localPrefs.floatingPet}
                    onChange={event => setLocalPrefs(saveLocalPreferences({ floatingPet: event.target.checked }))} /><span className="track" />
                </span></label>
                <p>
                  角色可以按住拖到任意位置，每个页面分别记住。任务计划页默认在概览卡右上，开启悬浮后，其他页面默认在右下角。
                  {customPages > 0 ? `已自定义 ${customPages} 个页面。` : "当前都是默认位置。"}
                </p>
              </div>
              <button
                className="btn btn-ghost btn-sm"
                disabled={customPages === 0}
                onClick={() => {
                  resetPetSpots();
                  setResetDone(true);
                }}
              >
                {resetDone && customPages === 0 ? "已恢复默认" : "恢复默认位置"}
              </button>
            </div>

            <div className="setting-row">
              <div>
                <label htmlFor="ai-allow-send">发送任务描述</label>
                <p id="ai-allow-send-hint">
                  允许玥玥把你的话、脱敏后的账号别名和时间表发给模型服务。关闭后只用本地规则。
                  密码、令牌和完整日志无论如何都不会发送。
                </p>
              </div>
              <label className="secondary-line">
                允许发送任务描述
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
              </label>
            </div>

            <div className="setting-row" data-setting="timeout">
              <div>
                <label htmlFor="ai-timeout">等待时间</label>
                <p>模型超过这个时间没有回应，就改用本地规则处理。</p>
              </div>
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
            </div>
          </>
        )}

        {message && (
          <p className={`cloud-msg cloud-msg-${message.kind}`} role={message.kind === "error" ? "alert" : "status"}>
            {message.text}
          </p>
        )}
        <p className="cloud-note">所有写入操作都会先生成计划，等你确认后才执行。</p>
      </div>
    </>
  );
}

function clearAndReadHistory() { clearSafeHistory(); return loadSafeHistory(); }
