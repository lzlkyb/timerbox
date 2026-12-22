import { loadLocalPreferences } from "./localPreferences";
import { useSyncExternalStore } from "react";
import { type PetIdleCue } from "../api/agent";
import { pickIdleCue, dueOf, initialPet, reducePet, visualOf, type PetEvent, type PetMachine, type PetVisual } from "./petState";

/**
 * 玥玥状态机放在组件外面：只有真正订阅它的地方（首页舞台、面板头像）跟着重渲染，
 * 任务列表、编辑器、顶栏这些都不因为玥玥换了个动作重画一遍。
 *
 * 定时器也只有这一个：它等状态机给出的下一个时刻，到点派发 tick；该出彩蛋时从里面挑一个。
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

function schedule() {
  if (typeof window === "undefined") return;
  window.clearTimeout(timer);
  timer = undefined;
  // 没有舞台在订阅（面板关闭、页面卸载、测试卸载）时不留悬空定时器
  if (!listeners.size) return;
  const due = dueOf(machine);
  if (due === null) return;
  timer = window.setTimeout(() => dispatch({ type: "tick", now: Date.now() }), Math.max(0, due - Date.now()));
}

/** 派发一个事件。状态机是纯函数，这里只负责排下一次 tick 和通知订阅者。 */
export function dispatch(event: PetEvent) {
  if (event.type === "enter" || event.type === "panel" || event.type === "result" || event.type === "greet") leavePet();
  const previousRest = machine.restPhase;
  machine = reducePet(machine, event);
  if (previousRest !== machine.restPhase && machine.restPhase === "play" && loadLocalPreferences().companionMode !== "quiet") {
    machine = reducePet(machine, { type: "cue", cue: "sitToy", now: event.now });
  }
  if (machine.cuePending) {
    if (loadLocalPreferences().companionMode === "quiet") {
      machine = { ...machine, cuePending: false };
    } else {
      const cue = pickIdleCue(lastCue, Math.random());
      lastCue = cue;
      machine = reducePet(machine, { type: "cue", cue, now: event.now });
    }
  }
  schedule();
  emit();
}

/** 靠近角色先让她看向用户，停顿后再招手；冷却避免鼠标来回经过时反复打断。 */
export function approachPet(now: number = Date.now()) {
  if (machine.panelOpen || machine.holding.length || machine.sleeping ||
      (lastApproachAt !== null && now - lastApproachAt < 12000)) return;
  dispatch({ type: "cue", cue: "look", now });
  if (visualOf(machine, now).cue !== "look") return;
  lastApproachAt = now;
  if (typeof window !== "undefined" && loadLocalPreferences().companionMode !== "quiet") {
    dispatch({ type: "reaction", kind: "tilt", now });
    window.clearTimeout(approachTimer);
    approachTimer = window.setTimeout(() => {
      approachTimer = undefined;
      dispatch({ type: "greet", greeting: "greet", now: Date.now() });
    }, 3000);
  }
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
  lastCue = null;
  lastApproachAt = null;
  if (typeof window !== "undefined") window.clearTimeout(approachTimer);
  approachTimer = undefined;
  schedule();
  emit();
}

export function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) schedule();
  return () => {
    listeners.delete(listener);
    if (!listeners.size) {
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
