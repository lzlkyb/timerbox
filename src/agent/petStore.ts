import { isDoNotDisturb } from "./companionReminders";
import { loadLocalPreferences, subscribeLocalAgentStorage, LOCAL_PREFERENCES_KEY, type LocalPreferences } from "./localPreferences";
import { useSyncExternalStore } from "react";
import { type PetIdleCue } from "../api/agent";
import { dueOf, initialPet, reducePet, visualOf, type PetEvent, type PetMachine, type PetVisual } from "./petState";

/**
 * 玥玥状态机放在组件外面：只有真正订阅它的地方（首页舞台、面板头像）跟着重渲染，
 * 任务列表、编辑器、顶栏这些都不因为玥玥换了个动作重画一遍。
 *
 * 状态机共用一个计时器，到点派发 tick。靠近招呼和舞台返程各自在离开时取消。
 */
let lastCue: PetIdleCue | null = null;
let lastApproachAt: number | null = null;
let approachTimer: number | undefined;

let machine: PetMachine = initialPet(Date.now());
let timer: number | undefined;
const listeners = new Set<() => void>();

function emit() {
  listeners.forEach(listener => listener());
}

const executors = new Set<"agent" | "local" | "sync">();
let walkAfter = 0;
let yawnPending = false;
let offPreferences: (() => void) | undefined;
let awayAt: number | null = null;
let blurred = false;

export function panelHidden() {
  return document.hidden || document.documentElement.hasAttribute("data-panel-paused");
}

const reducedQuery = "(prefers-reduced-motion: reduce)";

export function reducedMotion() {
  return document.documentElement.dataset.reduceMotion === "true" ||
    document.getElementById("view-settings")?.dataset.reducedMotion === "true" || !!window.matchMedia?.(reducedQuery).matches;
}

export function quietMotion(now = Date.now(), prefs = loadLocalPreferences()) {
  return panelHidden() || prefs.companionMode === "quiet" || isDoNotDisturb(now, prefs) || reducedMotion();
}

// 舞台、会话和编辑预览共用一份监听，设置页还没挂载时也能读取应用偏好。
function watchPreferences() {
  const refresh = () => {
    leavePet();
    dispatch({ type: "activity", now: Date.now() });
  };
  let reduced = reducedMotion();
  const changed = () => {
    // 切换窗口也会重写根属性，不能因此重置离开时长和唤醒动作。
    const next = reducedMotion();
    if (next === reduced) return;
    reduced = next;
    refresh();
  };
  const media = window.matchMedia?.(reducedQuery);
  media?.addEventListener("change", changed);
  const observer = new MutationObserver(changed);
  observer.observe(document.documentElement, { attributeFilter: ["data-reduce-motion"] });
  const settings = document.getElementById("view-settings");
  if (settings) observer.observe(settings, { attributeFilter: ["data-reduced-motion"] });
  const offStorage = subscribeLocalAgentStorage(key => { if (key === LOCAL_PREFERENCES_KEY) refresh(); });
  return () => {
    offStorage();
    observer.disconnect();
    media?.removeEventListener("change", changed);
  };
}

export function busySurface() {
  return blurred || !!document.querySelector('dialog[open], [aria-modal="true"]') ||
    !!document.activeElement?.matches('textarea, input, select, [contenteditable="true"]');
}

function schedule() {
  if (typeof window === "undefined") return;
  window.clearTimeout(timer);
  if (!listeners.size || panelHidden()) return;
  const prefs = loadLocalPreferences();
  let due = dueOf(machine, prefs.sleepMinutes * 60000);
  // 深睡时也要能准时进入/退出免打扰时段。
  if (prefs.doNotDisturb.enabled) {
    const hour = new Date();
    hour.setMinutes(60, 0, 0);
    due = Math.min(due ?? Infinity, hour.getTime());
  }
  if (due !== null) timer = window.setTimeout(() => dispatch({ type: "tick", now: Date.now() }), Math.max(0, due - Date.now()));
}

function between(min: number, max: number) {
  return Math.round(min + Math.random() * (max - min));
}

function canPlay(now: number, prefs: LocalPreferences) {
  return !quietMotion(now, prefs) && !busySurface() && !document.querySelector(".pet-stage:hover, .pet-stage:focus-visible, .pet-stage.is-dragging");
}

function idleCue(now: number, prefs: LocalPreferences): PetIdleCue | null {
  const lively = prefs.companionMode === "lively";
  const idle = now - machine.quietSince;
  if (!canPlay(now, prefs)) return null;
  if (idle < 30000) return Math.random() < (lively ? .8 : .4) ? (lastCue === "tilt" ? "look" : "tilt") : null;
  // 临睡前留够时间走到、停留、转身并回到原位。
  if (idle < prefs.sleepMinutes * 60000 - 96000 && prefs.autoWalk && !prefs.fixedPosition && now >= walkAfter && (prefs.walkArea === "window" || document.querySelector('#view-plan:not([hidden])'))) {
    walkAfter = now + (lively ? between(45000, 70000) : between(75000, 120000));
    return "walk";
  }
  if (idle < 60000 || (idle >= 120000 && Math.random() > (lively ? .7 : .35))) return null;
  const choices = (["sitDown", "sitToy", "handSuck", "roll", "look", "tilt"] as const).filter(cue => cue !== lastCue && (idle >= 120000 || cue === "sitDown" || cue === "sitToy" || cue === "handSuck"));
  return choices[Math.floor(Math.random() * choices.length)];
}

export function dispatch(event: PetEvent) {
  const { now } = event;
  const prefs = loadLocalPreferences();
  // 本地调度、同步和对话确认可能同时执行，一方结束不能提前释放另一方的占位。
  if ((event.type === "enter" || event.type === "leave") && event.state === "executing") {
    const owner = event.source ?? "agent";
    if (event.type === "enter") {
      if (executors.has(owner)) return;
      executors.add(owner);
    } else {
      if (!executors.delete(owner) || executors.size) return;
    }
  }
  if (["enter", "panel", "result", "greet"].includes(event.type) || event.type === "reaction" && event.kind === "pat") leavePet();
  const previous = machine;
  machine = reducePet(machine, event, prefs.sleepMinutes * 60000);
  // 保留正在执行的业务，静默期间结束的一次性反馈不在恢复时补播。
  if ((machine.flash || machine.reaction) && quietMotion(now, prefs)) {
    machine = { ...machine, flash: null, reaction: null };
  }
  if (machine === previous) return;
  if (event.type === "activity" || event.type === "panel" || event.type === "leave" || event.type === "result") {
    machine = { ...machine, nextCueAt: machine.quietSince + between(15000, 29500) };
  }
  // 困倦时间可能落在坐下或漫步中间。只保留一次交接机会，打断后不补播。
  if (event.type !== "tick" || machine.sleeping) yawnPending = false;
  else if (previous.restPhase !== "drowsy" && machine.restPhase === "drowsy") yawnPending = true;
  if (event.type === "tick" && !machine.flash && !machine.reaction && !machine.sleeping && !machine.panelOpen && !machine.holding.length) {
    const finished = previous.flash?.clip;
    let next: PetIdleCue | null = finished === "sitDown" ? "standUp" : finished === "yawn" ? "rubEyes"
      : yawnPending ? "yawn" : null;
    if (event.arrived === "away" && finished === "walk" && machine.restPhase !== "drowsy" && Math.random() < .5) {
      next = machine.restPhase === "play" ? "sitToy" : "look";
    }
    if (next && canPlay(now, prefs)) {
      machine = reducePet(machine, { type: "cue", cue: next, now });
      if (event.arrived === "away") lastCue = next;
    }
    if (machine.flash?.clip !== "standUp") yawnPending = false;
  }
  if (machine.cuePending) {
    const idle = now - machine.quietSince;
    const cue = idleCue(now, prefs);
    if (cue) {
      lastCue = cue;
      machine = reducePet(machine, { type: "cue", cue, now });
    }
    const nextCueAt = idle < 30000 ? machine.quietSince + between(32000, 55000)
      : now + (prefs.companionMode === "lively" ? between(16000, 26000) : between(30000, 42000));
    machine = { ...machine, nextCueAt, cuePending: false };
  }
  schedule();
  emit();
}

/** 收起与系统隐藏可能连续发生，用第一次离开到最后一次可见的时长判断。 */
function visibilityChanged(event: Event) {
  const now = Date.now();
  if (event.type === "blur") blurred = true;
  if (event.type === "focus") blurred = false;
  if (panelHidden() || blurred) {
    awayAt ??= now;
    leavePet();
    dispatch({ type: "interrupt", now });
    schedule();
    return;
  }
  if (awayAt === null) { schedule(); return; }
  const away = now - awayAt;
  awayAt = null;
  dispatch({ type: "tick", now });
  if (machine.holding.length || machine.panelOpen || quietMotion(now) || busySurface()) return;
  if (away < 30000) { dispatch({ type: "interrupt", now }); return; }
  // 长时间离开后只做一次欢迎，不叠加刚恢复时推算出来的睡醒动作。
  if (away >= 600000) machine = { ...machine, sleeping: false };
  dispatch({ type: "activity", now });
  if (away >= 180000) dispatch({ type: "greet", greeting: "greet", now });
  else dispatch({ type: "cue", cue: "look", now });
}

/** 靠近角色先让她看向用户，停顿后再招手；冷却避免鼠标来回经过时反复打断。 */
export function approachPet(now: number = Date.now()) {
  if (quietMotion(now) || blurred) return;
  if (machine.sleeping) { dispatch({ type: "activity", now }); return; }
  if (machine.panelOpen || machine.holding.length) return;
  if (lastApproachAt !== null && now - lastApproachAt < 12000) {
    if (machine.flash?.clip === "walk") dispatch({ type: "interrupt", now });
    if (now - lastApproachAt >= 6000 && !machine.flash) dispatch({ type: "cue", cue: "tilt", now });
    return;
  }
  if (machine.flash && machine.flash.clip !== "look") dispatch({ type: "interrupt", now });
  dispatch({ type: "cue", cue: "look", now });
  if (visualOf(machine, now).cue !== "look") return;
  lastApproachAt = now;
  window.clearTimeout(approachTimer);
  approachTimer = window.setTimeout(() => {
    approachTimer = undefined;
    if (!quietMotion() && machine.flash?.clip === "look") dispatch({ type: "greet", greeting: "greet", now: Date.now() });
  }, 3000);
}

/** 用户离开、打开聊天或开始业务时，取消尚未发生的招呼。 */
export function leavePet() {
  if (typeof window !== "undefined") window.clearTimeout(approachTimer);
  approachTimer = undefined;
}

/** 回到初始状态。测试在每次挂载前调用，避免上一用例的睡眠、面板开关等状态带到下一用例。 */
export function resetPet(now: number = Date.now()) {
  if (typeof window !== "undefined") window.clearTimeout(timer);
  timer = undefined;
  machine = initialPet(now);
  executors.clear();
  blurred = false;
  awayAt = null;
  walkAfter = 0;
  yawnPending = false;
  lastCue = null;
  lastApproachAt = null;
  if (typeof window !== "undefined") window.clearTimeout(approachTimer);
  approachTimer = undefined;
  schedule();
  emit();
}

export function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    window.addEventListener("blur", visibilityChanged);
    window.addEventListener("focus", visibilityChanged);
    document.addEventListener("visibilitychange", visibilityChanged);
    document.addEventListener("timerbox:panel-activity", visibilityChanged);
    offPreferences = watchPreferences();
    schedule();
  }
  return () => {
    listeners.delete(listener);
    if (!listeners.size) {
      window.removeEventListener("blur", visibilityChanged);
      window.removeEventListener("focus", visibilityChanged);
      document.removeEventListener("visibilitychange", visibilityChanged);
      document.removeEventListener("timerbox:panel-activity", visibilityChanged);
      offPreferences?.();
      offPreferences = undefined;
      leavePet();
      window.clearTimeout(timer);
      timer = undefined;
    }
  };
}

export function getPet(): PetMachine {
  return machine;
}

/** 订阅状态机本身。快照只在派发时变化，不会每次渲染都是新对象。 */
export function usePet(): PetMachine {
  return useSyncExternalStore(subscribe, getPet, getPet);
}

/** 订阅「此刻该显示什么」：占位的业务状态加还在播的一次性动作。 */
export function usePetVisual(): PetVisual {
  const current = usePet();
  return visualOf(current, Date.now());
}

/** 保持客户端与交互稿的键鼠打断规则一致。 */
export function trackPetActivity() {
  let last = 0;
  // 只在当天首次打开并且舞台空闲时问候，不打断用户刚开始的操作。
  const welcome = window.setTimeout(() => {
    const now = Date.now();
    const key = "timerbox.pet.welcome-day";
    const day = new Date(now).toDateString();
    // 回放和页面关切只占用当前舞台，没有写入全局状态机，开场招呼也必须让位。
    const stage = document.querySelector('.pet-stage [data-still="false"]')?.closest(".pet-stage");
    if (last || machine.flash || machine.reaction || machine.panelOpen || machine.holding.length ||
        !stage || stage.matches('[data-state]:not([data-state="idle"])') || !canPlay(now, loadLocalPreferences())) return;
    try {
      if (localStorage.getItem(key) === day) return;
      dispatch({ type: "greet", greeting: "greet", now });
      if (getPet().flash?.clip === "greet") localStorage.setItem(key, day);
    } catch { /* 无法记住日期时跳过自动招呼。 */ }
  }, 2000);
  const wake = (event: Event) => {
    const now = Date.now();
    // 视频换源也会触发 resize，不能把它当作窗口变化打断当前动作。
    if (event.type === "resize" && event.target !== event.currentTarget) return;
    if (event.type === "pointermove" && event.target instanceof Element && event.target.closest(".pet-stage")) return;
    if ((event.type === "pointermove" || event.type === "scroll" || event.type === "wheel") && now - last < 750) return;
    last = now;
    dispatch({ type: "activity", now });
  };
  const events = ["pointerdown", "keydown", "pointermove", "wheel", "scroll", "resize"];
  for (const type of events) window.addEventListener(type, wake, { capture: true, passive: true });
  return () => {
    window.clearTimeout(welcome);
    for (const type of events) window.removeEventListener(type, wake, true);
  };
}
