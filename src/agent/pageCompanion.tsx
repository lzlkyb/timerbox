import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { PET_VIDEO_SECONDS, type PetState } from "../api/agent";
import type { PetCue } from "./petClipLogic";
import { busySurface, dispatch } from "./petStore";

// 回放只改变当前舞台。历史成功不能写进实时任务的情绪、连胜或提醒记录。
const actions = {
  schedule: "look", replay: "thinking", replayOK: "success", replayFailed: "concern", replayPending: "waitConfirm",
  accounts: "tilt", authorization: "concern", binding: "waitConfirm",
  logs: "thinking", failed: "concern", uncertain: "waitConfirm",
  cloud: "look", offline: "concern", syncing: "executing", membership: "listening",
  settings: "listening", changed: "tilt",
} as const satisfies Record<string, PetState | PetCue>;
type Scene = keyof typeof actions;
type Page = "plan" | "accounts" | "logs" | "cloud" | "membership" | "settings";
type Signal = { page: Page; scene: Scene; key: string; reminder?: string };
const Publish = createContext<(signal: Signal | null) => void>(() => {});
const Current = createContext<Signal | null>(null);
const History = createContext<Map<Scene, number> | null>(null);

export function PageCompanion({ children }: { children: ReactNode }) {
  const [signal, set] = useState<Signal | null>(null);
  const history = useRef(new Map<Scene, number>());
  return <Publish.Provider value={set}><History.Provider value={history.current}>
    <Current.Provider value={signal}>{children}</Current.Provider>
  </History.Provider></Publish.Provider>;
}

/** 只由当前可见页面提供场景。键仅用于区分回执，不保存账号、表单或日志内容。 */
export function usePageScene(active: boolean, page: Page, scene: Scene, key = "", reminder?: string) {
  const publish = useContext(Publish);
  // 云端中心常驻，和设置页共用同一份同步状态。只由它持有执行占位，切页不提前结束。
  const syncing = page === "cloud" && scene === "syncing";
  useEffect(() => {
    if (!syncing) return;
    dispatch({ type: "enter", state: "executing", source: "sync", now: Date.now() });
    return () => dispatch({ type: "leave", state: "executing", source: "sync", now: Date.now() });
  }, [syncing]);
  useEffect(() => {
    if (!active) return;
    publish({ page, scene, key, reminder });
    return () => publish(null);
  }, [active, page, scene, key, reminder, publish]);
}

export function usePageAction(view: string, idle: boolean) {
  const current = useContext(Current);
  const history = useContext(History);
  const signal = current?.page === view ? current : null;
  const attempted = useRef<Signal | null>(null);
  const [playing, play] = useState<Signal | null>(null);
  const scene = signal?.scene;
  const syncing = scene === "syncing";
  const reviewing = scene?.startsWith("replay");
  const issue = scene === "authorization" || scene === "failed" || scene === "offline";
  useEffect(() => {
    if (!signal || !history || syncing || signal === attempted.current) return;
    // 切页、拖回放和连点设置时只响应最后一次。被业务抢占的片段不排队补播。
    const delay = reviewing || scene === "changed" ? 120 : 380;
    let end: number | undefined;
    const start = window.setTimeout(() => {
      attempted.current = signal;
      if (!idle || (busySurface() && !reviewing && scene !== "changed")) return;
      const now = Date.now();
      const previous = history.get(signal.scene);
      if (previous !== undefined && now - previous < (reviewing ? 4500 : 20000)) return;
      history.set(signal.scene, now);
      play(signal);
      // 走近、解码不占用关切的播放时间。正常由 ended 收尾，静态回退或解码中断才需要超时。
      const fallback = actions[signal.scene] === "concern" ? 2000 : 0;
      end = window.setTimeout(() => play(null), PET_VIDEO_SECONDS * 1000 + fallback);
    }, delay);
    return () => { window.clearTimeout(start); window.clearTimeout(end); play(null); };
  }, [signal, scene, history, reviewing, syncing, idle]);
  const active = idle && signal && (syncing || playing === signal);
  const action = active ? actions[signal.scene] : undefined;
  const onConcernEnded = action === "concern" ? () => play(current => current === signal ? null : current) : undefined;
  return { action, issue, reviewing, syncing, reminder: signal?.reminder, key: signal?.key, onConcernEnded };
}
