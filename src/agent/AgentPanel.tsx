import { useEffect, useMemo, useRef, useState, useLayoutEffect, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { ArrowUp, Check, ChevronRight, CircleAlert, ClipboardCheck, Clock3, ListChecks, Play, Settings2, ArrowDown, Copy, Ellipsis, MessageCircle, Pencil, Plus, Square, X } from "lucide-react";
import { type Account, type RunRecord } from "../api";
import { activity } from "../activity";
import { useLocalDay } from "../useNow";
import { AGENT_TOOLS, type AgentPage, type AgentProgress, type AgentQuota, type AgentResultAction, type AgentResultCard, type AgentStep, type PetState } from "../api/agent";
import Yue from "./Yue";
import { socialReaction } from "./companionInteraction";
import PlanCard, { type PlanPhase } from "./PlanCard";
import type { PlanLike, RuntimeLike, TurnLike } from "./types";
import { dispatch as petEvent } from "./petStore";
import { loadLocalPreferences, saveLocalPreferences, subscribeLocalAgentStorage, saveSafeHistoryEntry, type SafeHistoryTool } from "./localPreferences";
import "./agent.css";
import "./agent-upgrade.css";
import "./timeline.css";

type Entry =
  | { id: number; kind: "ask"; text: string; original: string; reply?: TurnLike; planIds: string[]; error?: string }
  | { id: number; kind: "result"; reply: TurnLike; taskId?: string; undo?: string; error?: string };
interface PlanView { plan: PlanLike; phase: PlanPhase; steps?: AgentStep[] }

const PAGE: Record<AgentPage, string> = { plan: "任务计划", accounts: "账号", logs: "执行日志", settings: "设置", cloud: "云端" };
const SOURCE_LABEL: Record<"demo" | "model" | "local", string> = {
  demo: "设计稿 · 演示数据",
  model: "模型服务",
  local: "本地规则",
};
const TOOL_ICON: Record<string, ReactNode> = { "task.list": <Clock3 size={14}/>, "task.get": <ListChecks size={14}/>, "run.list": <CircleAlert size={14}/>, "task.create": <ClipboardCheck size={14}/>, "task.run": <Play size={14}/>, "task.update": <Settings2 size={14}/>, "task.duplicate": <ClipboardCheck size={14}/>, "task.delete": <CircleAlert size={14}/>, "account.set_enabled": <Settings2 size={14}/>, "settings.update": <Settings2 size={14}/> };
const TOOL_LABEL: Record<string, string> = Object.fromEntries(AGENT_TOOLS.map(tool => [tool.name, tool.label]));
const danger = (card: AgentResultCard) => card.rows.some(row => row.tone === "danger");
const warn = (card: AgentResultCard) => card.rows.some(row => row.tone === "warn");

/** 模型这一轮进行到哪一步，显示在状态条上；没有过程事件时回落到通用文案 */
function progressText(progress: AgentProgress): string {
  switch (progress.step) {
    case "thinking": return "正在理解你说的话";
    case "reading": return "正在读取：" + (TOOL_LABEL[progress.tool] ?? progress.tool);
    case "planning": return "正在整理计划";
    case "executing": return "正在执行 " + progress.done + "/" + progress.total + " · " + progress.label;
    case "local": return "正在用本地规则处理";
    case "fallback": return "模型暂时不可用，改用本地规则处理";
    case "delta": return "正在回复";
  }
}

/** 云端官方 AI 的今日剩余额度文案；只有走云端且云端带回了额度才显示 */
function quotaText(quota: AgentQuota | null): string | null {
  if (!quota) return null;
  if (quota.remaining === undefined) return quota.limit > 0 ? `云端 AI 每日 ${quota.limit} 次` : "云端 AI 不限次数";
  return quota.limit > 0 ? `云端今日剩余 ${quota.remaining} / ${quota.limit} 次` : `云端今日剩余 ${quota.remaining} 次`;
}

function DayBrief({ logs, openLog }: { logs: RunRecord[]; openLog: (id: string) => void }) {
  const today = useLocalDay();
  const report = useMemo(() => activity(logs.filter(r => r.time.startsWith(today)), today, 1), [logs, today]);
  const latest = report.issue ?? report.latest;
  if (!latest) return <p>可以查安排、改时间，保存前我会先问你。</p>;
  return <button className="yue-brief" onClick={() => openLog(latest.id)}>
    <span>今日执行 {report.total} 次 · 成功 {report.done} 次 · 云端 {report.cloud} 次</span>
    <b>{report.issue ? report.attention + " 条异常或待核实 · 看最近一条" : "查看最近一次执行"}<ChevronRight size={14} /></b>
  </button>;
}

/**
 * 玥玥会话：一条时间线。用户消息 → 状态条 → 回复 → 结果卡或计划卡 → 执行进度 → 结果卡 → 继续追问。
 * 查询、创建、修改、执行都走同一套结构；面板关了再开，时间线和上下文还在。
 */
export default function AgentPanel({
  open, page, membership, logs, source = "local", modelName, runtime, accounts, collapsed,
  onClose, onOpenTask, onOpenResult, onOpenLogs, onOpenSettings, onRefresh, onNotify,
}: {
  open: boolean;
  page: AgentPage;
  membership?: boolean;
  logs?: RunRecord[];
  /** 这一份会话由什么在回答：正式软件传 model / local，设计稿是 demo */
  source?: "demo" | "model" | "local";
  /** 使用模型服务时的模型名，显示在更多选项与输入区下方 */
  modelName?: string;
  runtime: RuntimeLike;
  accounts: Account[];
  collapsed: boolean;
  onClose: () => void;
  onOpenTask: (id: string) => void;
  onOpenResult: (action: AgentResultAction) => void;
  onOpenLogs: () => void;
  /** 打开设置页的「AI 管家」分区 */
  onOpenSettings?: () => void;
  /** 计划确认后配置可能已变：让外层重新读取任务、状态与日志 */
  onRefresh?: () => void;
  onNotify: (text: string, tone?: "info" | "error") => void;
}) {
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  useEffect(() => subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences())), []);
  const [width, setWidth] = useState(window.innerWidth);
  const docked = width - (collapsed ? 56 : 200) >= 880;
  useEffect(() => {
    const resize = () => {
      setWidth(window.innerWidth);
      const body = bodyRef.current;
      if (body && nearBottom.current) body.scrollTop = body.scrollHeight;
    };
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const [target, setTarget] = useState<{ id: string; name: string; record?: boolean } | null>();
  const [more, setMore] = useState(false);
  const [showLatest, setLatest] = useState(false);
  const [previewing, setPreviewing] = useState(false);
  const ime = useRef(false);
  const request = useRef<string | null>(null);
  const [entries, setEntries] = useState<Entry[]>([]);
  const [plans, setPlans] = useState<Record<string, PlanView>>({});
  const [dismissed, setDismissed] = useState<number[]>([]);
  const [busy, setBusy] = useState<"" | "send" | "confirm">("");
  const [stopping, setStopping] = useState(false);
  const [progress, setProgress] = useState<AgentProgress | null>(null);
  const [streaming, setStreaming] = useState("");
  // 第一段流式文字到达时切到「说话」：用 ref 记着，避免在 setState 更新函数里触发别的更新
  const partial = useRef("");
  const streamingOpen = useRef(false);
  const [quota, setQuota] = useState<AgentQuota | null>(null);
  const [input, setInput] = useState("");
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const panelRef = useRef<HTMLElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const seq = useRef(0);
  const session = useRef("session-" + Math.random().toString(36).slice(2));
  const listenTimer = useRef<number | undefined>(undefined);
  const [composing, setComposing] = useState(false);
  const speakTimer = useRef<number | undefined>(undefined);
  const lastMode = useRef<"natural" | "lively">("natural");
  const enter = (state: PetState) => petEvent({ type: "enter", state, now: Date.now() });
  const leave = (state: PetState) => petEvent({ type: "leave", state, now: Date.now() });

  const draft = Object.values(plans).find(item => item.phase === "open")?.plan;
  const sourceText = source === "model" && modelName ? `模型服务 · ${modelName}` : SOURCE_LABEL[source];

  // 后端在每一轮里推过程事件（正在理解 / 正在读取哪项工具 / 改用本地规则 / 流式文字）
  useEffect(() => {
    return runtime.subscribe?.((step) => {
      if (!request.current || request.current !== step.requestId) return;
      if (step.step === "delta") {
        // 第一段文字到达：从「思考」切到「说话」，边生成边显示
        setProgress(null);
        if (!streamingOpen.current) {
          streamingOpen.current = true;
          if (panelRef.current) { leave("thinking"); enter("speaking"); }
        }
        partial.current += step.text;
        setStreaming(partial.current);
        return;
      }
      // 换阶段或降级时丢掉半截流式文字，以最终返回为准
      if (step.step === "thinking" || step.step === "fallback" || step.step === "local") {
        if (streamingOpen.current) { leave("speaking"); enter("thinking"); }
        streamingOpen.current = false;
        partial.current = "";
        setStreaming("");
      }
      setProgress(step);
    });
  }, [runtime]);

  const settle = (ok: boolean) => petEvent({ type: "result", ok, now: Date.now() });
  /** 回复出现时短暂进入「播报」 */
  const speak = (text = "") => {
    enter("speaking");
    window.clearTimeout(speakTimer.current);
    speakTimer.current = window.setTimeout(() => leave("speaking"), Math.max(1400, Math.min(3600, text.length * 55)));
  };

  function stopListening() {
    window.clearTimeout(listenTimer.current);
    setComposing(false);
    leave("listening");
  }
  function listenToInput() {
    if (busy) return;
    window.clearTimeout(speakTimer.current);
    leave("speaking");
    enter("listening");
    setComposing(true);
    window.clearTimeout(listenTimer.current);
    listenTimer.current = window.setTimeout(stopListening, 2200);
  }
  useEffect(() => () => {
    window.clearTimeout(speakTimer.current);
    window.clearTimeout(listenTimer.current);
  }, []);
  // 面板关掉时松开只属于对话的状态；等着确认的计划留着，首页角色会继续「等你确认」。
  // 「需要处理」是对话里看到危险结果给的担心，不是首页待办：关掉面板就松开，
  // 否则角色会一直停在「我来帮你看看」，直到下次发消息或点「稍后处理」。
  useEffect(() => {
    if (open) {
      if (streamingOpen.current) { leave("thinking"); enter("speaking"); }
      return;
    }
    window.clearTimeout(listenTimer.current);
    window.clearTimeout(speakTimer.current);
    setComposing(false);
    setMore(false);
    ime.current = false;
    (["listening", "speaking", "concern"] as PetState[]).forEach(leave);
  }, [open]);
  useLayoutEffect(() => {
    const field = inputRef.current;
    if (!field) return;
    field.style.height = "auto";
    field.style.height = Math.min(110, Math.max(22, field.scrollHeight)) + "px";
  }, [input, open, width]);
  useEffect(() => { if (open) inputRef.current?.focus(); }, [open]);
  // 查看详情和设置也会关闭会话，必须和关闭按钮共用同一个判断。
  const closeBlocked = busy === "confirm" || previewing;
  function closeFromPanel() {
    if (!closeBlocked) onClose();
  }
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || ime.current) return;
      if (more) { setMore(false); inputRef.current?.focus(); }
      else if (!docked || panelRef.current?.contains(document.activeElement)) closeFromPanel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, busy, more, docked, previewing, onClose]);
  // 新内容自动滚进来；但用户自己往上翻了，就别把他拽回底部
  const nearBottom = useRef(true);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    if (!entries.length) body.scrollTop = 0;
    else if (nearBottom.current) body.scrollTop = body.scrollHeight;
    else setLatest(true);
  }, [entries, plans, busy, open, streaming, progress, width, docked]);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body || !window.ResizeObserver) return;
    const observe = new ResizeObserver(() => {
      if (nearBottom.current) body.scrollTop = body.scrollHeight;
    });
    observe.observe(body);
    return () => observe.disconnect();
  }, [open]);
  function onScroll() {
    const body = bodyRef.current;
    if (body) nearBottom.current = body.scrollHeight - body.scrollTop - body.clientHeight < 80;
    if (nearBottom.current) setLatest(false);
  }

  function latest() {
    nearBottom.current = true;
    setLatest(false);
    if (bodyRef.current) bodyRef.current.scrollTop = bodyRef.current.scrollHeight;
  }

  async function ask(raw: string, selected = target, slot?: string) {
    const text = raw.trim();
    if (!text || request.current || previewing) return;
    latest();
    stopListening();
    if (raw === input) setInput("");
    const id = ++seq.current;
    const requestId = session.current + "-" + id;
    request.current = requestId;
    setEntries(items => [...items, { id, kind: "ask", original: text, text: slot ? "修改 " + slot : text, planIds: [] }]);
    setBusy("send");
    setProgress(null);
    streamingOpen.current = false;
    partial.current = "";
    setStreaming("");
    // 用户开口了：不再是在听；上一轮的「需处理」也让位，卡片还留在时间线里
    window.clearTimeout(speakTimer.current);
    leave("speaking"); leave("listening"); leave("concern"); enter("thinking");
    const reassureTimer = window.setTimeout(() => petEvent({ type: "reaction", kind: "reassure", now: Date.now() }), 8000);
    try {
      const selection = selected?.record ? { runId: selected.id } : selected ? { taskId: selected.id, slot,
        planId: draft?.tool === "task.update" && !draft.goal.startsWith("撤销对") ? draft.id : undefined } : undefined;
      const response = await runtime.send({ sessionId: session.current, requestId, text, page, selection });
      const turn = response.outcome === "cancelled" && partial.current && !response.reply?.includes(partial.current)
        ? { ...response, reply: partial.current + "\n" + (response.reply || "已停止生成。") } : response;
      if (turn.quota) setQuota(turn.quota);
      leave("thinking");
      leave("speaking");
      const plan = turn.plan;
      // 同一份草稿只在最近的修改下显示，避免旧卡片仍能提交。
      setEntries(items => items.map(item => {
        if (item.kind !== "ask") return item;
        if (item.id === id) return { ...item, reply: turn, planIds: plan ? [plan.id] : [] };
        return plan && item.planIds.includes(plan.id) ? { ...item, planIds: [] } : item;
      }));
      if (plan) {
        const taskId = (plan.args as { taskId?: string }).taskId;
        if (plan.tool === "task.update" && taskId) setTarget({ id: taskId, name: plan.target });
        setPlans(all => ({ ...all,
          ...(draft && draft.id !== plan.id ? { [draft.id]: { plan: draft, phase: "cancelled" as const } } : {}),
          [plan.id]: { plan, phase: "open" } }));
        leave("waitConfirm");
        if (turn.outcome === "awaiting_confirm") enter("waitConfirm");
      }
      const cards = turn.results ?? [];
      // 追问缺的字段时把焦点放回输入框，玥玥接着听
      if (turn.outcome === "need_input") inputRef.current?.focus();
      if (cards.some(danger)) { if (panelRef.current) enter("concern"); else settle(false); }
      else if (cards.some(warn)) enter("notice");
      else if (turn.outcome === "success") settle(true);
      else if (["failed", "uncertain", "unavailable"].includes(turn.outcome)) settle(false);
      else if (panelRef.current && turn.outcome !== "cancelled" && !plan) {
        speak(turn.reply ?? "");
        const reaction = socialReaction(text);
        if (reaction) petEvent({ type: "reaction", kind: reaction, now: Date.now() });
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setEntries(items => items.map(item => item.id === id && item.kind === "ask" ? { ...item, error: message } : item));
      leave("speaking");
      settle(false);
    } finally {
      window.clearTimeout(reassureTimer);
      streamingOpen.current = false;
      partial.current = "";
      setStreaming("");
      leave("thinking");
      request.current = null;
      setProgress(null);
      setStopping(false);
      setBusy("");
    }
  }

  async function confirm(planId: string) {
    if (request.current || previewing || plans[planId]?.phase !== "open") return;
    request.current = planId;
    const id = ++seq.current;
    latest();
    stopListening();
    window.clearTimeout(speakTimer.current);
    leave("speaking");
    setBusy("confirm");
    leave("listening");
    setPlans(all => ({ ...all, [planId]: { ...all[planId], phase: "running" } }));
    leave("waitConfirm"); enter("executing");
    try {
      const turn = await runtime.confirm(planId, steps => setPlans(all => ({ ...all, [planId]: { ...all[planId], steps } })), plans[planId].plan.tool);
      if (turn.quota) setQuota(turn.quota);
      if (turn.outcome === "awaiting_confirm" && turn.plan) {
        setPlans(all => ({ ...all, [planId]: { ...all[planId], phase: "open", plan: turn.plan! } }));
        setEntries(items => [...items, { id, kind: "result", reply: turn }]);
        leave("executing"); enter("waitConfirm");
        return;
      }
      const phase: PlanPhase = turn.outcome === "success" ? "succeeded" : turn.outcome === "failed" ? "failed" : "uncertain";
      saveSafeHistoryEntry({ at: Date.now(), tool: plans[planId].plan.tool as SafeHistoryTool, outcome: phase === "succeeded" ? "success" : "failure" });
      setPlans(all => ({ ...all, [planId]: { ...all[planId], phase, steps: turn.progress ?? all[planId].steps } }));
      // 修改成功才给「撤销这次修改」；撤销计划本身成功后不再给（旧值记录已清空）
      const updated = plans[planId].plan;
      const canUndo = phase === "succeeded" && updated.tool === "task.update" && !updated.goal.startsWith("撤销对");
      const taskId = updated.tool === "task.update" ? (updated.args as { taskId?: string }).taskId : undefined;
      setEntries(items => [...items.map(item => updated.tool === "task.update" && phase === "succeeded" && item.kind === "result" ? { ...item, undo: undefined } : item), { id, kind: "result", reply: turn, taskId, undo: canUndo ? planId : undefined }]);
      // 执行结果直接让角色庆祝或担忧，不先经过「播报」：结果已在时间线里
      if (turn.results?.some(danger)) enter("concern");
      else if (turn.outcome === "success" && turn.results?.some(warn)) enter("notice");
      // 云端触发只核对了队列状态，尚未拿到任务执行结果。
      else if (turn.outcome === "success" && updated.tool === "cloud.trigger") speak(turn.reply);
      else settle(turn.outcome === "success");
      onRefresh?.();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setPlans(all => {
        const current = all[planId];
        // 停在没走完的那一步上，进度卡不会一直转圈
        const steps = current?.steps?.map(step => step.state === "active" ? { ...step, state: "failed" as const } : step);
        return { ...all, [planId]: { ...current, phase: "uncertain", steps } };
      });
      setEntries(items => [...items, { id, kind: "result", error: "结果待核对，请先检查任务，避免重复操作。" + message, taskId: (plans[planId].plan.args as { taskId?: string }).taskId, reply: { mode: "local", outcome: "uncertain" } }]);
      settle(false);
      onRefresh?.();
    } finally {
      leave("executing");
      request.current = null;
      setProgress(null);
      setStopping(false);
      setBusy("");
    }
  }

  function cancel(planId: string) {
    void runtime.cancel(planId).catch(() => onNotify("计划已失效", "info"));
    saveSafeHistoryEntry({ at: Date.now(), tool: plans[planId].plan.tool as SafeHistoryTool, outcome: "cancelled" });
    setPlans(all => ({ ...all, [planId]: { ...all[planId], phase: "cancelled" } }));
    leave("waitConfirm");
  }

  /** 计划倒计时走到头：卡片置为已过期；没有别的待确认计划时松开「等你确认」 */
  function expire(planId: string) {
    setPlans(all => all[planId]?.phase === "open" ? { ...all, [planId]: { ...all[planId], phase: "expired" } } : all);
  }
  // 没有待确认的计划了（被取消、过期或已确认），角色不再保持「等你确认」。
  // 只在确实有「等你确认」占位时才松开，避免把刚进入的 waitConfirm 抢掉。
  const hasOpenPlan = Object.values(plans).some(view => view.phase === "open");
  const guidedPlan = useRef(false);
  useEffect(() => {
    if (!hasOpenPlan) {
      guidedPlan.current = false;
      leave("waitConfirm");
    } else {
      enter("waitConfirm");
      if (!guidedPlan.current) {
        guidedPlan.current = true;
        petEvent({ type: "reaction", kind: "guide", now: Date.now() });
      }
    }
  }, [hasOpenPlan]);
  // 计划在面板关闭时也会到点失效：由面板统一为每份待确认计划排一个到期定时器，
  // 到点把卡片标成已过期并松开「等你确认」，首页角色不会一直待在「等你确认」
  useEffect(() => {
    const timers: number[] = [];
    for (const [planId, view] of Object.entries(plans)) {
      const expiresAt = view.phase === "open" && typeof view.plan.expiresAt === "number" ? view.plan.expiresAt * 1000 : undefined;
      if (expiresAt === undefined) continue;
      const wait = expiresAt - Date.now();
      if (wait <= 0) {
        queueMicrotask(() => expire(planId));
        continue;
      }
      timers.push(window.setTimeout(() => expire(planId), wait));
    }
    return () => timers.forEach(timer => window.clearTimeout(timer));
  }, [plans]);

  /** 对话框里的 Tab 不跑出去：焦点在面板内循环，关闭后回到打开它的地方 */
  function trapFocus(event: ReactKeyboardEvent) {
    if (docked || event.key !== "Tab") return;
    const panel = panelRef.current;
    if (!panel) return;
    const items = Array.from(panel.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])')).filter(item => !item.closest("[hidden], [inert]"));
    if (!items.length) return;
    const first = items[0];
    const last = items[items.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function dismiss(id: number) {
    setDismissed(ids => [...ids, id]);
    leave("concern");
  }

  function resultCard(entry: Entry, card: AgentResultCard) {
    const id = entry.id;
    if (card.tool === "task.select_slot") {
      if (entry.kind !== "ask" || entry !== lastEntry) return null;
      return <div className="yue-choices" key={card.tool}>{card.rows.map(row => <button key={row.title} className="btn btn-ghost btn-sm" onClick={() => {
        const task = { id: row.id!, name: card.title };
        setTarget(task);
        void ask(entry.original, task, row.title);
      }}>{row.title}</button>)}</div>;
    }
    const taskRow = card.rows.find(row => row.id && row.action?.page === "plan");
    const alerting = danger(card) && !dismissed.includes(id);
    return <div className={"agent-result-card" + (alerting ? " agent-alert-card" : "")} key={"card-" + id + card.title}>
      <div className="agent-card-label"><span>{TOOL_ICON[card.tool]}{card.title}</span><span className="agent-card-time">{card.fetchedAt} 读取</span></div>
      {card.rows.map((row, index) => row.id && (!row.action || row.action.page === "plan") && (card.tool === "task.list" || card.tool === "task.get")
        ? <div key={index} className="yue-row">
          <button className="agent-task-row" disabled={!!busy || !!draft} aria-pressed={target?.id === row.id} onClick={() => { setTarget({ id: row.id!, name: row.title }); inputRef.current?.focus(); }}>
            <span><strong title={row.title}>{row.title}</strong><small>{row.subtitle}</small></span><b>{row.value}</b>
          </button>
          <button className="icon-btn" aria-label={"打开任务 " + row.title} disabled={closeBlocked} onClick={() => onOpenTask(row.id!)}><ChevronRight size={15}/></button>
        </div>
        : row.action?.page === "logs" && row.action.id
        ? <div key={index} className="yue-row">
          <button className="agent-task-row" disabled={closeBlocked} onClick={() => onOpenResult(row.action!)}><span><strong title={row.title}>{row.title}</strong><small>{row.subtitle}</small><small>{row.value}</small></span><ChevronRight size={14}/></button>
          <button className="icon-btn" aria-label="围绕这条记录提问" title="围绕这条记录提问" disabled={!!busy || !!draft} aria-pressed={target?.record && target.id === row.action.id}
            onClick={() => { setTarget({ id: row.action!.id!, name: "记录 · " + (row.subtitle || row.title), record: true }); inputRef.current?.focus(); }}><MessageCircle size={15}/></button>
        </div>
        : row.action
        ? <button type="button" className="agent-task-row" key={index} disabled={closeBlocked} onClick={() => onOpenResult(row.action!)}><span className="agent-task-time">{row.value}<small>{row.subtitle}</small></span><span><strong>{row.title}</strong><small>{row.action?.page === "logs" ? "查看执行记录" : row.action?.page === "accounts" ? "查看授权账号" : "打开任务"}</small></span><ChevronRight size={14}/></button>
        : <div className={"agent-fact" + (row.tone ? " is-" + row.tone : "")} key={index}><span>{row.title}</span><strong>{row.value}</strong>{row.subtitle && <small>{row.subtitle}</small>}</div>)}
      {!card.rows.length && <p className="agent-empty-result"><Check size={14}/>{card.note ?? "没有需要处理的内容"}</p>}
      {card.rows.length > 0 && card.note && <p className="agent-card-note">{card.note}</p>}
      {alerting && <div className="agent-card-footer">
        {taskRow && <button type="button" className="agent-text-button agent-link-with-icon" disabled={closeBlocked} onClick={() => onOpenTask(taskRow.id!)}>查看任务 <ChevronRight size={13}/></button>}
        <button type="button" className="agent-text-button agent-link-with-icon" disabled={closeBlocked} onClick={onOpenLogs}>查看执行记录 <ChevronRight size={13}/></button>
        <button type="button" className="btn btn-ghost btn-sm" onClick={() => dismiss(id)}>稍后处理</button>
      </div>}
    </div>;
  }

  const turnSource = (reply: TurnLike) => reply.notice?.startsWith("模型暂时不可用")
    ? "本地规则 · 模型不可用"
    : reply.mode === "model" ? `模型${reply.model ? ` · ${reply.model}` : ""}` : "本地规则";
  const lastEntry = entries[entries.length - 1];
  const runningBatch = Object.values(plans).some(item => item.phase === "running" && item.plan.tool === "task.run_batch");
  function resetConversation() {
    if (draft) cancel(draft.id);
    session.current = "session-" + Math.random().toString(36).slice(2);
    stopListening(); leave("concern"); leave("speaking");
    setTarget(undefined); setEntries([]); setPlans({}); setDismissed([]); setInput(""); setMore(false);
    latest(); inputRef.current?.focus();
  }
  function stop() {
    if (!runtime.stop || stopping) return;
    setStopping(true);
    const current = request.current;
    void runtime.stop(session.current).catch(() => {
      if (request.current === current) { setStopping(false); onNotify("停止请求未送达，请重试", "error"); }
    });
  }
  if (!open) return null;
  // 招手结束后静静倾听，不占用输入、流式回复或真实执行的状态。
  const portrait = <span className="yue-face"><Yue paused={false} portrait idlePose="listening"/></span>;
  return <div className={'agent-overlay yue-overlay' + (docked ? ' is-docked' : '')} onClick={closeFromPanel}>
    <aside ref={panelRef} onKeyDown={trapFocus} className="agent-panel yue-panel" role="dialog" aria-modal={!docked} aria-labelledby="agent-title" onClick={e => { e.stopPropagation(); if (more) setMore(false); }}>
      <header className="yue-head">
        {!!entries.length && portrait}<h2 id="agent-title">盒仔玥玥</h2>
        {target !== null && <button className="yue-context" disabled={!!busy || !!draft} title={draft ? '请先处理当前草稿' : '移除上下文'} onClick={() => { setTarget(null); inputRef.current?.focus(); }}><span>{target?.name ?? (membership ? "会员中心" : PAGE[page])}</span>{!draft && <X size={12}/>}</button>}
        <button className="icon-btn" aria-expanded={more} aria-label="更多选项" onClick={() => setMore(!more)}><Ellipsis size={18}/></button>
        <button className="icon-btn" aria-label="关闭盒仔玥玥" disabled={closeBlocked} onClick={closeFromPanel}><X size={17}/></button>
      </header>
      {more && <div className="yue-options" onClick={e => e.stopPropagation()}>
        <b>{sourceText}</b>{quota && <small className="agent-quota">{quotaText(quota)}</small>}<small>密码、令牌和完整日志不会发送。</small>
        <button aria-label="安静陪伴" aria-pressed={prefs.companionMode === 'quiet'} onClick={() => {
          if (prefs.companionMode !== 'quiet') lastMode.current = prefs.companionMode;
          saveLocalPreferences({ companionMode: prefs.companionMode === 'quiet' ? lastMode.current : 'quiet' });
        }}>安静陪伴{prefs.companionMode === 'quiet' && <Check size={14}/>}</button>
        <button aria-pressed={prefs.proactiveReminders} onClick={() => saveLocalPreferences({ proactiveReminders: !prefs.proactiveReminders })}>主动提醒{prefs.proactiveReminders && <Check size={14}/>}</button>
        <button disabled={closeBlocked} onClick={onOpenSettings}>模型设置</button>
        <button disabled={!!busy || previewing} onClick={resetConversation}>新对话<Plus size={14}/></button>
      </div>}
      <div className="agent-body" ref={bodyRef} onScroll={onScroll}>
        {!entries.length && <div className="agent-welcome yue-intro">{portrait}
          <h3>{page === "logs" ? "一起看看执行情况？" : "我在呀，想先做点什么？"}</h3>
          {logs ? <DayBrief logs={logs} openLog={id => onOpenResult({ page: "logs", id })} />
            : <p>可以查安排、改时间，保存前我会先问你。</p>}
          <div className="agent-prompts">
            <button onClick={() => void ask("看看今天的执行安排")}><Clock3 size={17}/><strong>查看今天的安排</strong><ChevronRight size={15}/></button>
            <button onClick={() => void ask("解释最近的失败记录")}><ListChecks size={17}/><strong>检查运行记录</strong><ChevronRight size={15}/></button>
          </div>
        </div>}
        {entries.map(entry => <div className="agent-turn" key={entry.id}>
          {entry.kind === "ask" && <div className="agent-message agent-message-user">
            <button className="icon-btn" aria-label="编辑重发" title="编辑重发" onClick={() => { setInput(entry.original); inputRef.current?.focus(); }}><Pencil size={13}/></button>
            <div className="agent-bubble"><p>{entry.text}</p></div></div>}
          {!entry.reply && !entry.error && <div className="agent-state-line agent-state-bar is-working" role="status">{progress ? progressText(progress) : streaming ? "正在回复…" : "正在理解你说的话"}</div>}
          {!entry.reply && streaming && <div className="agent-message agent-message-assistant agent-streaming"><div className="agent-bubble"><p>{streaming}</p></div></div>}
          {entry.error && <p role="alert">{entry.error}</p>}
          {(entry.reply?.reply || entry.reply?.notice) && <div className="agent-message agent-message-assistant"><div className="agent-bubble">
            {entry.kind === "ask" && (entry.reply.mode !== source || entry.reply.notice || entry.reply.model && entry.reply.model !== modelName) && <small className="agent-reply-source">{turnSource(entry.reply)}</small>}
            <p>{entry.reply.reply}</p>{entry.reply.notice && <small>{entry.reply.notice}</small>}</div>
            <button className="icon-btn" title="复制回答" aria-label="复制回答" onClick={async () => { try { await navigator.clipboard.writeText(entry.reply!.reply || entry.reply!.notice || ""); onNotify("已复制"); } catch { onNotify("请选中文字复制"); } }}><Copy size={13}/></button></div>}
          {entry.reply?.results?.map(card => resultCard(entry, card))}
          {entry.kind === "result" && entry.taskId && <div className="agent-inline-actions yue-actions">
            <button className="btn btn-ghost btn-sm" disabled={closeBlocked} onClick={() => onOpenTask(entry.taskId!)}>查看任务</button>
            {entry.undo && !draft && <span className="agent-undo"><button className="btn btn-ghost btn-sm" disabled={!!busy} onClick={() => void ask("撤销上一次修改", null)}>撤销这次修改</button></span>}
          </div>}
          {entry.kind === "ask" && entry.planIds.map(planId => plans[planId] && <PlanCard key={planId} plan={plans[planId].plan} phase={plans[planId].phase} steps={plans[planId].steps} accounts={accounts} runtime={runtime}
            busy={!!busy} onPreviewing={setPreviewing} onPlan={plan => setPlans(all => ({ ...all, [planId]: { ...all[planId], plan } }))} onConfirm={() => void confirm(planId)} onCancel={() => cancel(planId)} onLocate={onOpenTask} onExpire={() => expire(planId)}/>)}
        </div>)}
        {busy === "confirm" && <div className="agent-state-bar is-working" role="status">{progress ? progressText(progress) : "正在执行，完成后会回读核对"}</div>}
      </div>
      <div className="yue-compose">
        {showLatest && <button className="btn btn-ghost btn-sm yue-latest" onClick={latest}><ArrowDown size={13}/>回到最新</button>}
        {draft && draft.id !== lastEntry?.reply?.plan?.id && <button className="agent-text-button" onClick={() => bodyRef.current?.querySelector('[data-phase="open"]')?.scrollIntoView({ block: 'center' })}>查看待确认的草稿</button>}
        <form onSubmit={e => { e.preventDefault(); void ask(input); }}>
          <textarea ref={inputRef} rows={1} aria-label="向盒仔玥玥提问" value={input} onChange={e => { setInput(e.target.value); if (e.target.value) listenToInput(); else stopListening(); }}
            onBlur={stopListening} onCompositionStart={() => { ime.current = true; }} onCompositionEnd={() => { ime.current = false; }}
            onKeyDown={e => {
              if (e.key !== 'Enter' || e.shiftKey || ime.current || e.nativeEvent.isComposing || e.keyCode === 229) return;
              e.preventDefault(); void ask(input);
            }} placeholder={busy ? '可以先写下一条…' : draft ? '还想改哪里？直接告诉我' : target?.record ? '想了解这次执行的什么情况？' : target ? '想怎么调整这项任务？' : '和玥玥说说…'}/>
          {busy === "send" || runningBatch ? <button type="button" className="btn btn-ghost" disabled={stopping} aria-label={runningBatch ? "停止后续批量任务" : "停下这一轮"} onClick={stop}><Square size={14}/></button>
            : <button className="btn btn-primary" type="submit" aria-label="发送消息" disabled={!input.trim() || !!busy || previewing}><ArrowUp size={17}/></button>}
        </form>
        <div className="agent-compose-meta"><span className="agent-mode" title={sourceText}>{sourceText}</span>
          <span className="agent-input-presence">{composing ? "我在听，你慢慢说" : input ? "写好后按 Enter 发送" : "Shift + Enter 换行"}</span>
        </div>
      </div>
    </aside>
  </div>;
}
