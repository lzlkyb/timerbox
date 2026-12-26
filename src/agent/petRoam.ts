import { createContext, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { PET_VIDEO_SECONDS } from "../api/agent";
import { busySurface, dispatch, getPet, quietMotion } from "./petStore";
import { recentlyDragged } from "./petSpots";
import { loadLocalPreferences } from "./localPreferences";
import type { PetCue } from "./petClipLogic";
import type { PetPlace } from "./petSpace";

type Rect = Pick<DOMRect, "top" | "bottom" | "left" | "right">;

type Stride = "walk-left" | "walk-right" | "turn" | "jog";
// 方向只属于测量出路径的舞台，不能同步给聊天头像或后台页面。
export const StrideContext = createContext<Stride | null>(null);

export function planStride(start: number, distance: number, lively: boolean) {
  // 现有素材只有左转右和向右小跑。短距离纠偏直接迈步。
  const turn = start <= -80 && distance > 0;
  const stride = distance < 0 ? "walk-left" : lively && distance >= 140 ? "jog" : "walk-right";
  return { turn, stride } as const;
}

/** 只取脚下这条水平线上连续可达的距离，不能越过障碍去另一片空白。 */
export function walkSpace(area: Rect, body: Rect, obstacles: Rect[]) {
  let left = body.left - area.left;
  let right = area.right - body.right;
  if (body.top < area.top - 1 || body.bottom > area.bottom + 1 || left < 0 || right < 0) return null;
  for (const box of obstacles) {
    if (box.bottom <= body.top || box.top >= body.bottom || box.right <= box.left) continue;
    if (box.right <= body.left) left = Math.min(left, body.left - box.right - 16);
    else if (box.left >= body.right) right = Math.min(right, box.left - body.right - 16);
    else return null;
  }
  // 起点也必须能安全返回，不能从间距不足的手动落点出发。
  return left < -.5 || right < -.5 ? null : { left, right };
}

export function walkDistance(space: ReturnType<typeof walkSpace>, offset: number, random: number) {
  if (!space) return 0;
  if (offset) return (offset < 0 ? space.right : space.left) + .5 >= Math.abs(offset) ? -offset : 0;
  const max = Math.min(260, Math.floor(Math.max(space.left, space.right)));
  if (max < 80) return 0;
  return (space.left >= space.right ? -1 : 1) * Math.round(80 + random * (max - 80));
}

export function approachDistance(space: ReturnType<typeof walkSpace>, towardRight: boolean) {
  if (!space) return 0;
  const step = Math.min(24, Math.floor(towardRight ? space.right : space.left));
  return step < 12 ? 0 : towardRight ? step : -step;
}

function measure(stage: HTMLElement, zone: HTMLElement) {
  const body = stage.querySelector(".pet-character")!.getBoundingClientRect();
  if (!body.width) return null;
  // 拖到任务列表下方或页面侧边后，整块内容视为障碍，不能横穿表单或列表。
  if (stage.matches(".is-floating:not([data-docked])")) {
    const shell = stage.closest(".shell-main");
    const workspace = shell?.querySelector(":scope > .workspace");
    if (!shell || !workspace || loadLocalPreferences().walkArea === "valley") return null;
    const bounds = shell.getBoundingClientRect();
    return walkSpace({ top: Math.max(8, bounds.top), bottom: Math.min(window.innerHeight - 8, bounds.bottom),
      left: Math.max(8, bounds.left), right: Math.min(window.innerWidth - 8, bounds.right) },
      body, [workspace.getBoundingClientRect()]);
  }
  if (zone.matches(".schedule-pet-anchor") && (!zone.querySelector(".next-info") || zone.dataset.compact === "true")) return null;
  const area = zone.getBoundingClientRect();
  const obstacles: Rect[] = [];
  zone.querySelectorAll("button:not(.pet-stage), .next-execution, .day-plot, .day-slot-logos").forEach(el => obstacles.push(el.getBoundingClientRect()));
  // 标题容器会撑满整行，实际文字才是需要避开的区域。
  zone.querySelectorAll(".next-info > *").forEach(el => {
    const range = document.createRange();
    range.selectNodeContents(el);
    const box = el.getBoundingClientRect();
    for (const rect of range.getClientRects()) obstacles.push({ ...box.toJSON(), right: Math.min(box.right, rect.right) });
  });
  return walkSpace({ left: Math.max(8, area.left), top: Math.max(8, area.top),
    right: Math.min(window.innerWidth - 8, area.right), bottom: Math.min(window.innerHeight - 8, area.bottom) }, body, obstacles);
}

/** 只平移当前舞台。保存位置始终属于手动拖动，自动往返不写进位置记忆。 */
export function usePetRoam(ref: RefObject<HTMLButtonElement | null>, view: string, cue: PetCue | null, paused: boolean, dragging: boolean, resting: boolean,
  place?: PetPlace | null, approach = false) {
  const walking = cue === "walk";
  const [stride, setStride] = useState<Stride | null>(null);
  const offset = useRef(0);
  const returnAt = useRef(0);
  useLayoutEffect(() => {
    const stage = ref.current;
    const zone = stage?.closest<HTMLElement>(".schedule-pet-anchor, .pet-dock");
    if (!stage || !zone) return;
    const reset = () => {
      offset.current = 0;
      returnAt.current = 0;
      stage.style.transform = "";
    };
    // 悬浮页已经监听布局，换空位时先撤掉旧通道的偏移。
    if (place !== undefined) return reset;
    const check = () => {
      if (offset.current && !walkDistance(measure(stage, zone), offset.current, 0)) {
        reset();
        if (getPet().flash?.clip === "walk") dispatch({ type: "interrupt", now: Date.now() });
      }
    };
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(check);
    observer?.observe(zone);
    const character = stage.querySelector(".pet-character");
    if (character) observer?.observe(character);
    const workspace = stage.closest(".shell-main")?.querySelector(":scope > .workspace");
    if (workspace) observer?.observe(workspace);
    const changes = new MutationObserver(check);
    const overview = zone.querySelector(".schedule-board");
    if (overview) changes.observe(overview, { childList: true, characterData: true, subtree: true });
    window.addEventListener("resize", check);
    return () => {
      changes.disconnect();
      observer?.disconnect();
      window.removeEventListener("resize", check);
      reset();
    };
  }, [ref, view, dragging, paused, place]);

  useLayoutEffect(() => {
    const stage = ref.current;
    const zone = stage?.closest<HTMLElement>(".schedule-pet-anchor, .pet-dock");
    if (!stage || !zone || paused || dragging) return;
    // 空白与舞台都用静止时的坐标，不能把动画中的偏移再次算入可行距离。
    const available = () => place === undefined ? measure(stage, zone) : place &&
      { left: place.left + offset.current, right: place.right - offset.current };
    if (cue === "roll") {
      const space = available();
      if (!space || Math.max(space.left, space.right) < 80) dispatch({ type: "interrupt", now: Date.now() });
      return;
    }
    const blocked = () => {
      const prefs = loadLocalPreferences();
      return !prefs.autoWalk || prefs.fixedPosition || (prefs.walkArea === "valley" && view !== "plan") ||
        recentlyDragged(view) || quietMotion(Date.now(), prefs) || busySurface() || stage.matches(":hover, :focus-visible") ||
        !!stage.querySelector('[data-still="true"]');
    };
    if (!walking && !approach) {
      if (!resting || !offset.current) return;
      // 玩耍或短暂注视不会重新抽取整段停留时间。用户刚操作过则继续等。
      const sleepAt = getPet().quietSince + loadLocalPreferences().sleepMinutes * 60000;
      returnAt.current ||= Math.min(Date.now() + 15000 + Math.random() * 30000, sleepAt - 73000);
      let timer: number;
      const returnHome = () => {
        const now = Date.now();
        const pet = getPet();
        if (!offset.current || pet.panelOpen || pet.sleeping || pet.restPhase === "drowsy" || pet.flash || pet.reaction || pet.holding.length) return;
        const delay = pet.quietSince + 15000 - now;
        if (delay > 0 || blocked()) {
          // 输入框失焦和鼠标移开不一定改变角色状态，不能只靠下一次渲染恢复返程。
          timer = window.setTimeout(returnHome, delay > 0 ? delay : 3000);
          return;
        }
        dispatch({ type: "cue", cue: "walk", now });
      };
      timer = window.setTimeout(returnHome, Math.max(0, returnAt.current - Date.now()));
      return () => window.clearTimeout(timer);
    }
    const stop = () => {
      if (getPet().flash?.clip === "walk") dispatch({ type: "interrupt", now: Date.now() });
    };
    returnAt.current = 0;
    const start = offset.current;
    const space = blocked() ? null : available();
    const distance = walking ? walkDistance(space, start, Math.random()) :
      start ? 0 : approachDistance(space, place?.towardRight ?? false);
    if (!distance) { stop(); return; }
    const plan = planStride(start, distance, loadLocalPreferences().companionMode === "lively");
    const speed = plan.stride === "jog" ? 82 : 35 + Math.random() * 20;
    const duration = walking ? Math.max(start ? 350 : 2000, Math.abs(distance) * 1000 / speed) : 480;
    const now = performance.now();
    const begin = now + (plan.turn ? PET_VIDEO_SECONDS * 1000 : 0);
    setStride(plan.turn ? "turn" : plan.stride);
    let turning = plan.turn;
    let nextCheck = now + 150;
    let frame: number;
    const move = (time: number) => {
      if (time >= nextCheck) {
        const space = available();
        const remaining = start + distance - offset.current;
        if (blocked() || !space || (remaining > 0 ? space.right : space.left) + .5 < Math.abs(remaining)) { setStride(null); stop(); return; }
        nextCheck = time + 150;
      }
      if (time < begin) { frame = requestAnimationFrame(move); return; }
      if (turning) { turning = false; setStride(plan.stride); }
      const progress = Math.min(1, (time - begin) / duration);
      offset.current = start + distance * progress;
      stage.style.transform = offset.current ? "translateX(" + offset.current + "px)" : "";
      if (progress < 1) frame = requestAnimationFrame(move);
      else if (!walking) setStride(null);
      else if (getPet().flash?.clip === "walk") dispatch({ type: "tick", arrived: start ? "home" : "away", now: Date.now() });
    };
    frame = requestAnimationFrame(move);
    return () => { cancelAnimationFrame(frame); setStride(null); };
  }, [ref, view, cue, walking, paused, dragging, resting, place, approach]);
  return walking || approach ? stride : null;
}
