import Yue from "./Yue";
import { usePageAction } from "./pageCompanion";
import PetStage from "./PetStage";
import { useEffect, useRef, useState } from "react";
import { leavePet, busySurface, quietMotion, usePet, usePetVisual } from "./petStore";
import { PET_STATE_LABEL, PET_STATE_MIN_MS, type PetState } from "../api/agent";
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
      ({ plan: "我在看今天的安排", accounts: "我在看账号状态", logs: "我在看执行记录", cloud: "我在看云端状态", settings: "我陪你调整设置", membership: "我陪你看看会员权益" } as Record<string, string>)[view] ??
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
export default function PetStageLive({ view, paused = false, floating = false, pending = [], onGreet, onOpen }: {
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
  const [, refresh] = useState(0);
  useEffect(() => subscribeLocalAgentStorage(() => refresh(value => value + 1)), []);
  const preferences = loadLocalPreferences();
  const quiet = paused || quietMotion(Date.now(), preferences);
  const free = !quiet && !machine.panelOpen && !machine.holding.length && !visual.reaction && !visual.cue && visual.state === "idle";
  const page = usePageAction(view, free);
  const items = page.reviewing ? [] : pending.length ? pending : page.reminder ? [page.reminder] : [];
  const key = items.join("\u001f");
  const id = key ? reminderEventId(pending.length ? key : [view, page.key, key].join("\u001f")) : null;
  const allowed = free && preferences.proactiveReminders && !busySurface();
  const stageRef = useRef<HTMLButtonElement>(null);
  const reminder = useReminder(id, allowed, machine.quietSince, view, stageRef);
  const action = reminder ?? page.action;
  const cue = action === "guide" || action === "look" || action === "tilt" ? action : null;
  const state = action && action !== "guide" && action !== "look" && action !== "tilt" ? action : visual.state;
  const spots = usePetSpots();
  const spot = savedPetSpot(spots, view);
  let status = petStatus(visual, view);
  if (page.syncing && state === "executing") status = "正在同步本机计划";
  else if (visual.state === "idle" && !visual.cue) {
    if (machine.restPhase === "drowsy") status = "有点困了，准备休息";
    else if (machine.mood && Date.now() < machine.moodUntil) status = machine.mood === "success" ? "刚才的事情处理好啦，继续陪你" : "我陪你一起处理";
    else if (page.reviewing) status = "我在看这次执行的回放";
  }
  return <PetStage
    stageRef={stageRef}
    view={view}
    scale={preferences.petScale}
    paused={quiet}
    approach={page.issue && action === "concern"}
    state={state}
    cue={cue ?? visual.cue}
    reaction={quiet ? null : visual.reaction}
    status={status}
    speech={quiet ? null : petSpeech(visual, reminder ? items : [])}
    floating={floating || spot !== null}
    spot={spot}
    onMove={(next) => setPetSpot(view, next)}
    onGreet={onGreet}
    onAway={leavePet}
    onOpen={onOpen}
  ><Yue key={view} paused={paused} social={action} onConcernEnded={page.onConcernEnded}/></PetStage>;
}

// 提醒只在所属页面播放。切页或开始操作立即取消，不把上个页面的指引带到新页面。
function useReminder(id: string | null, allowed: boolean, since: number, view: string, stageRef: React.RefObject<HTMLButtonElement | null>) {
  const [phase, set] = useState<{ id: string; since: number; action: "notice" | "guide" } | null>(null);
  useEffect(() => {
    if (!id || !allowed) return;
    let guide: number | undefined;
    let finish: number | undefined;
    let space: MutationObserver | undefined;
    const show = () => {
      const now = Date.now();
      if (busySurface() || quietMotion() || !canShowReminder(id, now)) return;
      const stage = stageRef.current;
      if (!stage || stage.querySelector('[data-still="true"]')) return;
      // 折叠侧栏或时间轴时可能只容得下人物，等有位置展示文字再消耗这次提醒。
      const anchor = stage.closest(".schedule-pet-anchor");
      // 气泡在播放前本就隐藏，只检查布局是否允许展示。
      const collapsed = stage.classList.contains("is-anchored") && anchor?.getAttribute("data-compact") === "true";
      if (collapsed || stage.matches('[data-no-space], [data-compact="alone"]') || window.matchMedia?.("(max-width: 580px)").matches) {
        space ??= new MutationObserver(show);
        space.observe(stage, { attributeFilter: ["data-no-space", "data-compact", "class"] });
        if (anchor) space.observe(anchor, { attributeFilter: ["data-compact"] });
        window.addEventListener("resize", show);
        return;
      }
      space?.disconnect();
      window.removeEventListener("resize", show);
      markReminderShown(id, now);
      set({ id, since, action: "notice" });
      guide = window.setTimeout(() => set({ id, since, action: "guide" }), PET_STATE_MIN_MS.notice!);
      finish = window.setTimeout(() => set(null), PET_STATE_MIN_MS.notice! * 2);
    };
    const start = window.setTimeout(show, Math.max(0, since + 8000 - Date.now()));
    return () => {
      space?.disconnect();
      window.removeEventListener("resize", show);
      window.clearTimeout(start);
      window.clearTimeout(guide);
      window.clearTimeout(finish);
      set(null);
    };
  }, [id, allowed, since, view, stageRef]);
  return allowed && phase && phase.id === id && phase.since === since ? phase.action : undefined;
}
