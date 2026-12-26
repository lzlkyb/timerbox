import PetStage from "./PetStage";
import { useEffect, useRef, useState } from "react";
import { leavePet, dispatch, getPet, busySurface, quietMotion, usePet, usePetVisual } from "./petStore";
import { PET_STATE_LABEL, type PetState } from "../api/agent";
import { savedPetSpot } from "./petLayout";
import { setPetSpot, usePetSpots } from "./petSpots";
import { canShowReminder, markReminderShown, reminderEventId } from "./companionReminders";
import { loadLocalPreferences, subscribeLocalAgentStorage } from "./localPreferences";

/** 角色旁常驻的短状态语：待机时按当前页面说，其它状态按状态说 */
export function petStatus(visual: { state: PetState; cue: string | null }, view: string): string {
  if (visual.cue) return ({
    look: "在看你呢", greet: "你好呀，我在这里", bye: "下次见呀",
    guide: "这里有一项安排", walk: "活动一下小脚丫", sitToy: "陪你玩一会儿",
    tilt: "让我瞧瞧", sitDown: "坐一会儿", standUp: "起来活动一下",
    yawn: "有点困了", rubEyes: "揉揉眼睛，准备休息",
    handSuck: "乖乖陪着你", roll: "伸伸手，翻个身",
  } as Record<string, string>)[visual.cue] ?? "陪着你";
  if (visual.state === "idle") {
    return (
      ({ plan: "我在看今天的安排", accounts: "我在看账号状态", logs: "我在看执行记录" } as Record<string, string>)[view] ??
      "告诉我想做什么"
    );
  }
  return PET_STATE_LABEL[visual.state];
}

/** 只有需要用户注意时才出现的气泡：一次性结果动作优先，其次是首页待处理事项 */
export function petSpeech(visual: { state: PetState; cue?: string | null }, pending: string[] = []) {
  if (visual.state === "success") return "耶，完成啦！";
  if (visual.cue === "greet") return "我看到你啦，来聊聊？";
  if (visual.cue === "look") return "在看你呢";
  if (visual.cue === "bye") return "下次见，我在这里";
  if (visual.state === "concern") return "我来帮你看看";
  if (pending.length === 1) return pending[0];
  if (pending.length > 1) return "有 " + pending.length + " 项待处理，请查看待处理列表";
  if (visual.cue === "guide") return "这里有一项安排，看看吗？";
  return null;
}

/**
 * 跟着状态机走的舞台。只有它订阅玥玥的状态：换动作时重绘的是这一小块，
 * 任务列表、编辑器这些不跟着重画。
 *
 * 位置按页记忆（petSpots）：拖动松手写进 localStorage；计划页没拖过时仍走卡内锚定插槽。
 */
export default function PetStageLive({ children, view, paused = false, floating = false, pending = [], onGreet, onOpen }: {
  children?: React.ReactNode;
  view: string;
  paused?: boolean;
  floating?: boolean;
  /** 首页当前需要用户处理的事项；有内容时角色旁出现气泡 */
  pending?: string[];
  onGreet: () => void;
  onOpen: () => void;
}) {
  const visual = usePetVisual();
  const machine = usePet();
  const shownReminder = useRef<{ id: string; started: number; guided: boolean } | null>(null);
  const [, refreshReminder] = useState(0);
  const preferences = loadLocalPreferences();
  const pendingKey = pending.join("\u001f");
  const reminderId = pending.length ? reminderEventId(pendingKey) : null;
  const readyAt = machine.quietSince + 8000;
  const quiet = paused || quietMotion(Date.now(), preferences);
  const allowed = preferences.proactiveReminders && !quiet;
  const idle = allowed && !busySurface() && !machine.panelOpen && !machine.holding.length && !visual.reaction && !visual.cue && visual.state === "idle";
  const reminderReady = reminderId && idle && Date.now() >= readyAt && canShowReminder(reminderId, Date.now());
  const current = shownReminder.current;
  const showing = current && current.id === reminderId && current.started === machine.quietSince && allowed && !busySurface() &&
    !machine.panelOpen && !machine.holding.length && (visual.state === "notice" || visual.cue === "guide" || (idle && !current.guided));
  useEffect(() => subscribeLocalAgentStorage(() => refreshReminder(value => value + 1)), []);
  useEffect(() => {
    // 空闲期内可能没有动画或数据更新，单独唤醒一次以检查提醒。
    if (!reminderId || !idle || reminderReady) return;
    const delay = readyAt - Date.now();
    if (delay <= 0) return;
    const timer = window.setTimeout(() => refreshReminder(value => value + 1), delay);
    return () => window.clearTimeout(timer);
  }, [idle, readyAt, reminderId, reminderReady]);
  useEffect(() => {
    // 只有仍然是同一条待办且用户没操作过，才从提醒卡接到指引。
    if (showing && current && idle && !current.guided) {
      current.guided = true;
      dispatch({ type: "cue", cue: "guide", now: Date.now() });
    } else if (!showing) {
      shownReminder.current = null;
      if (!reminderId || !reminderReady) return;
      const now = Date.now();
      dispatch({ type: "enter", state: "notice", now });
      if (getPet().flash?.clip !== "notice") return;
      shownReminder.current = { id: reminderId, started: now, guided: false };
      markReminderShown(reminderId, now);
    }
  }, [reminderReady, reminderId, current, showing, idle]);
  const spots = usePetSpots();
  const spot = savedPetSpot(spots, view);
  let status = petStatus(visual, view);
  if (visual.state === "idle" && !visual.cue) {
    if (machine.restPhase === "drowsy") status = "有点困了，准备休息";
    else if (machine.mood && Date.now() < machine.moodUntil) status = machine.mood === "success" ? "刚才的事情处理好啦，继续陪你" : "我陪你一起处理";
  }
  return (
    <PetStage
      children={children}
      view={view}
      scale={preferences.petScale}
      paused={paused}
      state={visual.state}
      cue={visual.cue}
      reaction={quiet ? null : visual.reaction}
      status={status}
      speech={quiet ? null : showing || reminderReady ? petSpeech(visual, pending) : petSpeech(visual)}
      // 计划页没拖过时走卡内锚定插槽；拖过或其它页面都按坐标悬浮
      floating={floating || spot !== null}
      spot={spot}
      onMove={(next) => setPetSpot(view, next)}
      onGreet={onGreet}
      onAway={leavePet}
      onOpen={onOpen}
    />
  );
}
