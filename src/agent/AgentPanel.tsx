import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { ArrowUp, Check, ChevronRight, CircleAlert, ClipboardCheck, Clock3, ListChecks, Play, Settings2, Sparkles, X } from "lucide-react";
import { type Account } from "../api";
import { AGENT_TOOLS, type AgentPage, type AgentProgress, type AgentQuota, type AgentResultAction, type AgentResultCard, type AgentStep, type PetState } from "../api/agent";
import { clipFor, petAvatar, type PetCue } from "./petClips";
import PlanCard, { type PlanPhase } from "./PlanCard";
import type { PlanLike, RuntimeLike, TurnLike } from "./types";
import { dispatch as petEvent, usePetVisual } from "./petStore";
import { socialReaction } from "./companionInteraction";
import { loadLocalPreferences, saveLocalPreferences, subscribeLocalAgentStorage, saveSafeHistoryEntry, type SafeHistoryTool } from "./localPreferences";
import "./agent.css";
import "./agent-upgrade.css";
import "./timeline.css";

type Entry =
  | { id: number; kind: "ask"; text: string; reply?: TurnLike; planIds: string[]; error?: string }
  | { id: number; kind: "result"; reply: TurnLike; undo?: string; error?: string };
interface PlanView { plan: PlanLike; phase: PlanPhase; steps?: AgentStep[] }

const PAGE: Record<AgentPage, string> = { plan: "任务计划", accounts: "账号", logs: "执行日志", settings: "设置", cloud: "云端" };
const SOURCE_LABEL: Record<"demo" | "model" | "local", string> = {
  demo: "设计稿 · 演示数据",
  model: "模型服务",
  local: "本地规则",
};
const PRESENCE: Record<PetState, string> = { idle: "醒着呢", listening: "正在听", thinking: "正在查", executing: "执行中", speaking: "正在说", waitConfirm: "等你确认", concern: "需要处理", success: "完成啦", notice: "看到了", sleep: "打盹中", wake: "醒啦" };
const TOOL_ICON: Record<string, ReactNode> = { "task.list": <Clock3 size={14}/>, "task.get": <ListChecks size={14}/>, "run.list": <CircleAlert size={14}/>, "task.create": <ClipboardCheck size={14}/>, "task.run": <Play size={14}/>, "task.update": <Settings2 size={14}/>, "task.duplicate": <ClipboardCheck size={14}/>, "task.delete": <CircleAlert size={14}/>, "account.set_enabled": <Settings2 size={14}/>, "settings.update": <Settings2 size={14}/> };
const TOOL_LABEL: Record<string, string> = Object.fromEntries(AGENT_TOOLS.map(tool => [tool.name, tool.label]));
const danger = (card: AgentResultCard) => card.rows.some(row => row.tone === "danger");
const warn = (card: AgentResultCard) => card.rows.some(row => row.tone === "warn");

function PetSprite({ state, cue, className }: { state: PetState; cue: PetCue | null; className: string }) {
  const clip = clipFor(state, cue);
  const style = { animationName: clip.key === "idle" ? "pet-idle" : undefined, animationTimingFunction: clip.key === "idle" ? "steps(1, end)" : undefined, backgroundImage: 'url("' + clip.src + '")', "--pet-frames": clip.frames, "--pet-duration": clip.duration + "s" } as CSSProperties;
  return <span key={clip.key} className={className + " agent-pet-sprite " + (clip.loop ? "is-loop" : "is-once")} style={style} aria-hidden="true"/>;
}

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

/**
 * 玥玥会话：一条时间线。用户消息 → 状态条 → 回复 → 结果卡或计划卡 → 执行进度 → 结果卡 → 继续追问。
 * 查询、创建、修改、执行都走同一套结构；面板关了再开，时间线和上下文还在。
 */
export default function AgentPanel({
  open, page, source = "local", modelName, runtime, accounts, taskCount, enabledTaskCount, accountCount,
  onClose, onOpenTask, onOpenResult, onOpenLogs, onOpenSettings, onRefresh, onNotify,
}: {
  open: boolean;
  page: AgentPage;
  /** 这一份会话由什么在回答：正式软件传 model / local，设计稿是 demo */
  source?: "demo" | "model" | "local";
  /** 使用模型服务时的模型名，显示在副标题与输入区下方 */
  modelName?: string;
  runtime: RuntimeLike;
  accounts: Account[];
  /** 顶部上下文里的任务与账号数量 */
  taskCount: number;
  enabledTaskCount: number;
  accountCount: number;
  onClose: () => void;
  onOpenTask: (id: string) => void;
  onOpenResult: (action: AgentResultAction) => void;
  onOpenLogs: () => void;
  /** 打开设置页的「AI 管家」分区；设计稿不传时只提示位置 */
  onOpenSettings?: () => void;
  /** 计划确认后配置可能已变：让外层重新读取任务、状态与日志 */
  onRefresh?: () => void;
  onNotify: (text: string, tone?: "info" | "error") => void;
}) {
  // 只有这一块订阅玥玥的状态：换动作时重绘的是面板头，不动整个页面
  const pet = usePetVisual();
  const [companionMode, setCompanionMode] = useState(() => loadLocalPreferences().companionMode);
  useEffect(() => subscribeLocalAgentStorage(() => setCompanionMode(loadLocalPreferences().companionMode)), []);
  const onPetEvent = petEvent;
  const [entries, setEntries] = useState<Entry[]>([]);
  const [plans, setPlans] = useState<Record<string, PlanView>>({});
  const [dismissed, setDismissed] = useState<number[]>([]);
  const [busy, setBusy] = useState<"" | "send" | "confirm">("");
  const [stopping, setStopping] = useState(false);
  const [progress, setProgress] = useState<AgentProgress | null>(null);
  const [streaming, setStreaming] = useState("");
  // 第一段流式文字到达时切到「说话」：用 ref 记着，避免在 setState 更新函数里触发别的更新
  const streamingOpen = useRef(false);
  const [quota, setQuota] = useState<AgentQuota | null>(null);
  const [input, setInput] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const panelRef = useRef<HTMLElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const seq = useRef(0);
  const session = useRef("session-" + Math.random().toString(36).slice(2));
  const listenTimer = useRef<number | undefined>(undefined);
  const [composing, setComposing] = useState(false);
  const speakTimer = useRef<number | undefined>(undefined);
  /** 过程事件回调里也要切角色状态，用 ref 拿最新的 enter（不把回调跟着每次渲染重订阅） */
  const enterRef = useRef<(state: PetState) => void>(() => {});

  const sourceText = source === "model" && modelName ? `模型服务 · ${modelName}` : SOURCE_LABEL[source];

  // 后端在每一轮里推过程事件（正在理解 / 正在读取哪项工具 / 改用本地规则 / 流式文字）
  useEffect(() => {
    if (!open) {
      setProgress(null);
      streamingOpen.current = false;
      setStreaming("");
      return;
    }
    return runtime.subscribe?.((step) => {
      if (step.step === "delta") {
        // 第一段文字到达：从「思考」切到「说话」，边生成边显示
        setProgress(null);
        if (!streamingOpen.current) {
          streamingOpen.current = true;
          enterRef.current("speaking");
        }
        setStreaming(text => text + step.text);
        return;
      }
      // 换阶段或降级时丢掉半截流式文字，以最终返回为准
      if (step.step === "thinking" || step.step === "fallback" || step.step === "local") {
        streamingOpen.current = false;
        setStreaming("");
      }
      setProgress(step);
    });
  }, [open, runtime]);

  const enter = (state: PetState) => onPetEvent({ type: "enter", state, now: Date.now() });
  enterRef.current = enter;
  const leave = (state: PetState) => onPetEvent({ type: "leave", state, now: Date.now() });
  const settle = (ok: boolean) => onPetEvent({ type: "result", ok, now: Date.now() });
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
    if (open) return;
    window.clearTimeout(listenTimer.current);
    window.clearTimeout(speakTimer.current);
    setComposing(false);
    (["listening", "thinking", "speaking", "executing", "concern"] as PetState[]).forEach(leave);
  }, [open]);
  // 打开那一刻焦点在哪——通常是首页的角色。只在 open 变化时记一次，
  // 之后的重渲染不覆盖（下面的聚焦会把焦点挪进输入框）
  const openerRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (open) openerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }, [open]);
  useEffect(() => {
    if (!open) return;
    inputRef.current?.focus();
  }, [open]);
  /** 用户自己关掉面板：焦点回到打开它的元素，键盘用户不用从头再 Tab 一遍。
   *  确认执行中不关（Esc 和遮罩都拦），否则会看不到执行进度与结果。 */
  function closeFromPanel() {
    if (busy === "confirm") return;
    onClose();
    openerRef.current?.focus();
  }
  // Esc 关闭面板；执行中不关。监听只在面板打开时注册一次，忙不忙、怎么关都从 ref 里读：
  // 页面上还有一个全局的按键监听（记录用户活动），它一触发就会重渲染。监听要是跟着重渲染
  // 反复卸载再注册，正在派发的这次按键就正好落在「旧的已卸载、新注册的不算」的空档里，
  // 真实浏览器里 Esc 永远不生效（事件循环不会在两个监听之间让出，所以页面测试发现不了）
  const busyRef = useRef(busy);
  const closeRef = useRef(onClose);
  useEffect(() => {
    busyRef.current = busy;
    closeRef.current = onClose;
  });
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || busyRef.current === "confirm") return;
      event.stopPropagation();
      closeRef.current();
      openerRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);
  // 新内容自动滚进来；但用户自己往上翻了，就别把他拽回底部
  const nearBottom = useRef(true);
  useEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    if (nearBottom.current) body.scrollTop = body.scrollHeight;
  }, [entries, plans, busy, open]);
  function onScroll() {
    const body = bodyRef.current;
    if (body) nearBottom.current = body.scrollHeight - body.scrollTop - body.clientHeight < 80;
  }

  async function ask(raw: string) {
    const text = raw.trim();
    if (!text || busy) return;
    const social = socialReaction(text);
    if (social) {
      stopListening();
      setInput("");
      const id = ++seq.current;
      const reply = social === "thanks" ? "嘿嘿，收到你的夸夸啦，我会一直在这里陪你。" : "晚安呀，今天辛苦啦。想聊或需要我帮忙时，随时叫我。";
      setEntries(items => [...items, { id, kind: "ask", text, reply: { mode: "local", outcome: "success", reply }, planIds: [] }]);
      speak(reply);
      petEvent({ type: "reaction", kind: social, now: Date.now() });
      return;
    }
    stopListening();
    setInput("");
    const id = ++seq.current;
    setEntries(items => [...items, { id, kind: "ask", text, planIds: [] }]);
    setBusy("send");
    setProgress(null);
    streamingOpen.current = false;
    setStreaming("");
    // 用户开口了：不再是在听；上一轮的「需处理」也让位，卡片还留在时间线里
    leave("listening"); leave("concern"); enter("thinking");
    const reassureTimer = window.setTimeout(() => petEvent({ type: "reaction", kind: "reassure", now: Date.now() }), 8000);
    try {
      const turn = await runtime.send({ sessionId: session.current, text, page });
      if (turn.quota) setQuota(turn.quota);
      // 补回同一张计划卡时，卡片留在第一次出现的地方，这里只更新内容
      setEntries(items => items.map(item => item.id === id && item.kind === "ask"
        ? { ...item, reply: turn, planIds: turn.plan && !items.some(other => other.kind === "ask" && other.planIds.includes(turn.plan!.id)) ? [turn.plan.id] : [] }
        : item));
      if (turn.plan) {
        setPlans(all => ({ ...all, [turn.plan!.id]: { plan: turn.plan!, phase: all[turn.plan!.id]?.phase ?? "open" } }));
        leave("waitConfirm");
        if (turn.outcome === "awaiting_confirm") enter("waitConfirm");
      }
      const cards = turn.results ?? [];
      // 追问缺的字段时把焦点放回输入框，玥玥接着听
      if (turn.outcome === "need_input") { inputRef.current?.focus(); enter("listening"); }
      if (cards.some(danger)) enter("concern");
      else if (cards.some(warn)) enter("notice");
      if (turn.outcome === "success") settle(true);
      else speak(turn.reply ?? "");
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setEntries(items => items.map(item => item.id === id && item.kind === "ask" ? { ...item, error: message } : item));
      settle(false);
    } finally {
      window.clearTimeout(reassureTimer);
      setProgress(null);
      streamingOpen.current = false;
      setStreaming("");
      leave("thinking");
      setBusy("");
    }
  }

  async function confirm(planId: string) {
    if (busy || plans[planId]?.phase !== "open") return;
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
        setEntries(items => [...items, { id: ++seq.current, kind: "result", reply: turn }]);
        leave("executing"); enter("waitConfirm");
        return;
      }
      const phase: PlanPhase = turn.outcome === "success" ? "succeeded" : turn.outcome === "failed" ? "failed" : "uncertain";
      saveSafeHistoryEntry({ at: Date.now(), tool: plans[planId].plan.tool as SafeHistoryTool, outcome: phase === "succeeded" ? "success" : "failure" });
      setPlans(all => ({ ...all, [planId]: { ...all[planId], phase, steps: turn.progress ?? all[planId].steps } }));
      // 修改成功才给「撤销这次修改」；撤销计划本身成功后不再给（旧值记录已清空）
      const updated = plans[planId].plan;
      const canUndo = phase === "succeeded" && updated.tool === "task.update" && !updated.goal.startsWith("撤销对");
      setEntries(items => [...items, { id: ++seq.current, kind: "result", reply: turn, undo: canUndo ? planId : undefined }]);
      // 执行结果直接让角色庆祝或担忧，不先经过「播报」：结果已在时间线里
      if (turn.results?.some(danger)) enter("concern");
      settle(turn.outcome === "success");
      onRefresh?.();
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setPlans(all => {
        const current = all[planId];
        // 停在没走完的那一步上，进度卡不会一直转圈
        const steps = current?.steps?.map(step => step.state === "active" ? { ...step, state: "failed" as const } : step);
        return { ...all, [planId]: { ...current, phase: "uncertain", steps } };
      });
      setEntries(items => [...items, { id: ++seq.current, kind: "result", error: message, reply: { mode: "local", outcome: "uncertain" } }]);
      settle(false);
      onRefresh?.();
    } finally {
      leave("executing");
      setBusy("");
    }
  }

  function cancel(planId: string) {
    void runtime.cancel(planId);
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
    if (event.key !== "Tab") return;
    const panel = panelRef.current;
    if (!panel) return;
    const items = Array.from(panel.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])'));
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

  function stateLabel(): string {
    if (busy === "send") return progress ? progressText(progress) : streaming ? "正在回复…" : "正在理解你说的话";
    if (busy === "confirm") return "正在执行 · 完成后我会回读核对";
    const last = entries[entries.length - 1];
    if (last?.kind === "ask" && last.reply?.outcome === "awaiting_confirm" && last.reply.plan) {
      const phase = plans[last.reply.plan.id]?.phase;
      if (phase === "open") return "计划已整理好，等你确认";
      if (phase === "expired") return "计划已过期 · 需要的话让玥玥重新整理";
    }
    if (last?.kind === "ask" && last.reply?.outcome === "need_input") return "还差一点信息，补上就能整理好";
    if (last?.kind === "result") return last.reply.outcome === "success" ? "已完成 · 结果已核对" : last.reply.outcome === "uncertain" ? "结果待核对 · 没有重复执行" : "执行未确认 · 已停止重试";
    return "查询、草稿、执行和结果都留在同一条会话里";
  }

  function bar(text: string, tone?: string) {
    return <div className={"agent-state-bar" + (tone ? " is-" + tone : "")} role="status"><span className="agent-state-dot"/><span>{text}</span></div>;
  }

  function resultCard(id: number, card: AgentResultCard) {
    const alerting = danger(card) && !dismissed.includes(id);
    return <div className={"agent-result-card" + (alerting ? " agent-alert-card" : "")} key={"card-" + id + card.title}>
      <div className="agent-card-label"><span>{TOOL_ICON[card.tool]}{card.title}</span><span className="agent-card-time">{card.fetchedAt} 读取</span></div>
      {card.rows.map((row, index) => row.action || row.id && (card.tool === "task.list" || card.tool === "task.get")
        ? <button type="button" className="agent-task-row" key={index} onClick={() => row.action ? onOpenResult(row.action) : onOpenTask(row.id!)}><span className="agent-task-time">{row.value}<small>{row.subtitle}</small></span><span><strong>{row.title}</strong><small>{row.action?.page === "logs" ? "查看执行记录" : row.action?.page === "accounts" ? "查看授权账号" : "打开任务"}</small></span><ChevronRight size={14}/></button>
        : <div className={"agent-fact" + (row.tone ? " is-" + row.tone : "")} key={index}><span>{row.title}</span><strong>{row.value}</strong>{row.subtitle && <small>{row.subtitle}</small>}</div>)}
      {!card.rows.length && <p className="agent-empty-result"><Check size={14}/>{card.note ?? "没有需要处理的内容"}</p>}
      {card.rows.length > 0 && card.note && <p className="agent-card-note">{card.note}</p>}
      {alerting && <div className="agent-card-footer">
        <button type="button" className="agent-text-button agent-link-with-icon" onClick={() => { const first = card.rows.find(row => row.id); if (first) onOpenTask(first.id!); else onOpenLogs(); }}>查看任务 <ChevronRight size={13}/></button>
        <button type="button" className="agent-text-button agent-link-with-icon" onClick={onOpenLogs}>查看执行记录 <ChevronRight size={13}/></button>
        <button type="button" className="btn btn-ghost btn-sm" onClick={() => dismiss(id)}>稍后处理</button>
      </div>}
    </div>;
  }

  const bubble = (text: string) => <div className="agent-message agent-message-assistant"><span className="agent-avatar"><img className="pet-avatar-art" src={petAvatar} alt=""/></span><div className="agent-bubble"><p>{text}</p></div></div>;
  const replyBlock = (id: number, reply: TurnLike | undefined, error?: string) => error
    ? <div className="agent-message agent-message-assistant"><span className="agent-avatar"><img className="pet-avatar-art" src={petAvatar} alt=""/></span><div className="agent-bubble"><p role="alert">{error}</p></div></div>
    : !reply
      ? streaming
        ? <>
          {bar("正在回复…", "working")}
          <div className="agent-message agent-message-assistant agent-streaming"><span className="agent-avatar"><img className="pet-avatar-art" src={petAvatar} alt=""/></span><div className="agent-bubble"><p>{streaming}</p></div></div>
        </>
        : bar("正在理解，并读取当前工作区…", "working")
      : <>
        {bar(reply.outcome === "answered" ? "已读取当前工作区" : reply.outcome === "need_input" ? "还差一点信息" : reply.outcome === "awaiting_confirm" ? "已整理成计划，等你确认" : reply.outcome === "success" ? "已执行并回读核对" : reply.outcome === "uncertain" ? "结果待核对" : "有需要处理的事", reply.outcome === "success" ? "success" : reply.outcome === "failed" || reply.outcome === "uncertain" ? "alert" : undefined)}
        {reply.reply && <div className="agent-message agent-message-assistant"><span className="agent-avatar"><img className="pet-avatar-art" src={petAvatar} alt=""/></span><div className="agent-bubble"><p>{reply.reply}</p>{reply.notice && <small>{reply.notice}</small>}</div></div>}
        {reply.results?.map(card => resultCard(id, card))}
      </>;

  const lastEntry = entries[entries.length - 1];
  const waiting = busy === "" && !lastEntry?.error && !(lastEntry?.kind === "ask" && lastEntry.reply?.plan && plans[lastEntry.reply.plan.id]?.phase === "open");
  const lastOutcome = lastEntry?.kind === "result" ? lastEntry.reply.outcome : undefined;
  const runningBatch = Object.values(plans).some(item => item.phase === "running" && item.plan.tool === "task.run_batch");

  if (!open) return null;
  return <div className="agent-overlay" onClick={closeFromPanel}>
    <aside ref={panelRef} className="agent-panel" role="dialog" aria-modal="true" aria-labelledby="agent-title" onClick={event => event.stopPropagation()} onKeyDown={trapFocus}>
      <header className="agent-head">
        <div className="agent-heading">
          <span className="agent-mark"><PetSprite state={pet.state} cue={pet.cue} className="agent-mark-sprite"/></span>
          <div>
            <div className="agent-title-line"><h2 id="agent-title">盒仔玥玥</h2><span className="agent-live"><i/>{PRESENCE[pet.state]}</span></div>
            <p>TimerBox 的电子伙伴 · {sourceText}</p>
          </div>
        </div>
        <button type="button" className="icon-btn" aria-label="关闭盒仔玥玥" onClick={closeFromPanel}><X size={18}/></button>
      </header>

      <div className="agent-context">
        <span className="agent-context-icon"><ListChecks size={14}/></span>
        <div><strong>正在查看：{PAGE[page]}</strong><span>{taskCount} 项任务 · {accountCount} 个启用账号 · 本机工作区</span></div>
      </div>
      <div className={"agent-state-line" + (busy === "confirm" ? " is-working" : lastOutcome === "success" ? " is-success" : lastEntry?.error || lastOutcome === "failed" || lastOutcome === "uncertain" ? " is-alert" : "")} role="status" aria-live="polite">
        <span className="agent-state-dot"/><strong>{stateLabel()}</strong><small>查询、草稿、执行和结果都留在同一条会话里</small>
      </div>

      <div className="agent-body" ref={bodyRef} onScroll={onScroll}>
        {entries.length === 0 && <div className="agent-welcome">
          <div className="agent-welcome-intro"><PetSprite state={pet.state} cue={pet.cue} className="agent-welcome-avatar"/><div><span className="agent-welcome-kicker">你的 TimerBox 小助手</span><h3>{page === "logs" ? "一起看看执行情况？" : page === "accounts" ? "要看看账号状态吗？" : page === "settings" ? "想调整哪项设置？" : "嗨，今天想先处理什么？"}</h3><p>查任务、看记录，或者直接告诉我想创建的计划。</p></div></div>
          <div className="agent-workspace-glance"><span><i/>已连接当前工作区</span><span>{enabledTaskCount} 项启用任务 · {accountCount} 个账号</span></div>
          <div className="agent-prompts"><span>可以从这里开始</span>
            <button type="button" onClick={() => void ask("看看今天的执行安排")}><span><strong>查看今天的安排</strong><small>任务和下一次执行时间</small></span><ChevronRight size={15}/></button>
            <button type="button" onClick={() => void ask("解释最近的失败记录")}><span><strong>检查运行记录</strong><small>一起看看异常和失败原因</small></span><ChevronRight size={15}/></button>
            <button type="button" onClick={() => void ask("帮我创建一个刷步任务")}><span><strong>创建一个新任务</strong><small>玥玥会先出计划，你确认后才保存</small></span><ChevronRight size={15}/></button>
          </div>
          <p className="agent-welcome-note"><Sparkles size={13}/>涉及保存或执行时先给你确认 · 密码、令牌和完整日志不会发送</p>
        </div>}

        {entries.map(entry => <div className="agent-turn" key={entry.id}>
          {entry.kind === "ask" && <div className="agent-message agent-message-user"><div className="agent-bubble"><p>{entry.text}</p></div></div>}
          {entry.kind === "result" && !entry.error && bar(entry.reply.outcome === "success" ? "已执行，并重新读取核对" : entry.reply.outcome === "uncertain" ? "结果还不确定，需要你核对" : "执行没有确认成功", entry.reply.outcome === "success" ? "success" : "alert")}
          {entry.kind === "ask" ? replyBlock(entry.id, entry.reply, entry.error)
            : entry.error ? bubble(entry.error)
              : <>
                {entry.reply.reply && bubble(entry.reply.reply)}
                {entry.reply.results?.map(card => resultCard(entry.id, card))}
                {entry.undo && <div className="agent-inline-actions agent-undo"><button type="button" className="btn btn-ghost btn-sm" onClick={() => void ask("撤销上一次修改")}>撤销这次修改</button></div>}
              </>}
          {entry.kind === "ask" && entry.planIds.map(planId => plans[planId] && <PlanCard key={planId} plan={plans[planId].plan} phase={plans[planId].phase} steps={plans[planId].steps} accounts={accounts} runtime={runtime}
            onPlan={plan => setPlans(all => ({ ...all, [planId]: { ...all[planId], plan } }))} onConfirm={() => void confirm(planId)} onCancel={() => cancel(planId)} onLocate={onOpenTask} onExpire={() => expire(planId)}/>)}
        </div>)}

        {entries.length > 0 && waiting && !dismissed.includes(lastEntry.id) && <div className="agent-followup"><span>还要继续处理吗？</span><button type="button" className="agent-text-button" onClick={() => inputRef.current?.focus()}>继续问玥玥</button></div>}
      </div>

      <div className="agent-compose">
        <p className="agent-input-presence" aria-live="polite">{busy ? (progress ? progressText(progress) : busy === "confirm" ? "正在核对执行结果，你可以先写下一个问题" : "正在处理，你可以先写下一个问题") : composing ? "我在听，你慢慢说" : input.trim() ? "不用着急，写好后发给我" : "我在这里，想好了再叫我"}</p>
        <form onSubmit={event => { event.preventDefault(); void ask(input); }}>
          {/* 用户输入优先；停顿后安静等待，不催促，也不干扰仍在处理的请求。 */}
          <input ref={inputRef} value={input} onChange={event => { setInput(event.target.value); listenToInput(); }} onFocus={listenToInput} onBlur={stopListening} placeholder="和盒仔玥玥说说，你想查什么或做什么" aria-label="向盒仔玥玥提问"/>
          {busy === "send"
            ? <button className="btn btn-ghost" type="button" aria-label="停下这一轮" disabled={stopping} onClick={() => { setStopping(true); void runtime.stop?.(session.current).finally(() => setStopping(false)); }}>{stopping ? "正在停…" : "停"}</button>
            : busy === "confirm" && runningBatch
              ? <button className="btn btn-ghost" type="button" aria-label="停止后续批量任务" disabled={stopping} onClick={() => { setStopping(true); void runtime.stop?.(session.current).finally(() => setStopping(false)); }}>{stopping ? "正在停…" : "停止后续"}</button>
              : <button className="btn btn-primary" type="submit" disabled={!input.trim() || !!busy} aria-label="发送消息"><ArrowUp size={16}/></button>}
        </form>
        <div className="agent-compose-meta"><button type="button" aria-label="安静陪伴" aria-pressed={companionMode === "quiet"} title="安静时减少主动玩耍和招手，任务处理与聊天照常回应" onClick={() => {
          const next = companionMode === "quiet" ? "lively" : "quiet";
          setCompanionMode(saveLocalPreferences({ companionMode: next }).companionMode);
        }}>{companionMode === "quiet" ? "安静陪伴" : "活泼陪伴"}</button><span><Sparkles size={12}/>只通过已授权的应用能力操作</span>{quotaText(quota) && <span className="agent-quota">{quotaText(quota)}</span>}<span className="agent-mode">{sourceText}</span><button type="button" onClick={() => onOpenSettings ? onOpenSettings() : onNotify("模型服务在设置页的「AI 管家」里配置")}>模型设置</button></div>
      </div>
    </aside>
  </div>;
}
