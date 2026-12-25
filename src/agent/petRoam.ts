import { useLayoutEffect, useRef, type RefObject } from "react";
import { busySurface, dispatch, getPet, quietMotion } from "./petStore";
import { recentlyDragged } from "./petSpots";
import { loadLocalPreferences } from "./localPreferences";

type Rect = Pick<DOMRect, "top" | "bottom" | "left" | "right">;

/** 只取脚下这条水平线上连续可达的距离，不能越过障碍去另一片空白。 */
export function walkSpace(area: Rect, body: Rect, obstacles: Rect[]) {
  let left = body.left - area.left;
  let right = area.right - body.right;
  if (body.top < area.top - 1 || body.bottom > area.bottom + 1 || left < 0 || right < 0) return null;
  for (const box of obstacles) {
    if (box.bottom <= body.top || box.top >= body.bottom || box.right <= box.left) continue;
    if (box.right <= body.left) left = Math.min(left, body.left - box.right - 6);
    else if (box.left >= body.right) right = Math.min(right, box.left - body.right - 6);
    else return null;
  }
  return { left, right };
}

export function walkDistance(space: ReturnType<typeof walkSpace>, offset: number, random: number) {
  if (!space) return 0;
  if (offset) return (offset < 0 ? space.right : space.left) + .5 >= Math.abs(offset) ? -offset : 0;
  const max = Math.min(260, Math.floor(Math.max(space.left, space.right)));
  if (max < 80) return 0;
  return (space.left >= space.right ? -1 : 1) * Math.round(80 + random * (max - 80));
}

function measure(stage: HTMLElement, zone: HTMLElement) {
  const body = stage.querySelector(".pet-character")!.getBoundingClientRect();
  if (!body.width || (zone.matches(".schedule-pet-anchor") && !zone.querySelector(".next-info"))) return null;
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
  return walkSpace({ left: Math.max(0, area.left), top: Math.max(0, area.top),
    right: Math.min(window.innerWidth, area.right), bottom: Math.min(window.innerHeight, area.bottom) }, body, obstacles);
}

/** 只平移当前舞台。保存位置始终属于手动拖动，自动往返不写进位置记忆。 */
export function usePetRoam(ref: RefObject<HTMLButtonElement | null>, view: string, walking: boolean, paused: boolean, dragging: boolean, resting: boolean) {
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
    const check = () => {
      if (offset.current && !walkDistance(measure(stage, zone), offset.current, 0)) {
        reset();
        if (getPet().flash?.clip === "walk") dispatch({ type: "interrupt", now: Date.now() });
      }
    };
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(check);
    observer?.observe(zone);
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
  }, [ref, view, dragging, paused]);

  useLayoutEffect(() => {
    const stage = ref.current;
    const zone = stage?.closest<HTMLElement>(".schedule-pet-anchor, .pet-dock");
    if (!stage || !zone || paused || dragging) return;
    const blocked = () => {
      const prefs = loadLocalPreferences();
      return !prefs.autoWalk || prefs.fixedPosition || (prefs.walkArea === "valley" && view !== "plan") ||
        recentlyDragged(view) || quietMotion(Date.now(), prefs) || busySurface() || stage.matches(":hover, :focus-visible") ||
        !!stage.querySelector('[data-still="true"]');
    };
    if (!walking) {
      if (!resting || !offset.current) return;
      // 玩耍或短暂注视不会重新抽取整段停留时间。用户刚操作过则继续等。
      returnAt.current ||= Date.now() + 15000 + Math.random() * 30000;
      const timer = window.setTimeout(() => {
        const now = Date.now();
        const pet = getPet();
        if (!blocked() && !pet.panelOpen && !pet.sleeping && pet.restPhase !== "drowsy" && now - pet.quietSince >= 15000) {
          dispatch({ type: "cue", cue: "walk", now });
        }
      }, Math.max(0, returnAt.current - Date.now()));
      return () => window.clearTimeout(timer);
    }
    const stop = () => {
      if (getPet().flash?.clip === "walk") dispatch({ type: "interrupt", now: Date.now() });
    };
    returnAt.current = 0;
    const start = offset.current;
    const distance = blocked() ? 0 : walkDistance(measure(stage, zone), start, Math.random());
    if (!distance) { stop(); return; }
    const duration = Math.max(start ? 350 : 2000, Math.abs(distance) * 1000 / (35 + Math.random() * 20));
    const begin = performance.now();
    let nextCheck = begin + 150;
    let frame: number;
    const move = (time: number) => {
      if (time >= nextCheck) {
        const space = measure(stage, zone);
        const remaining = start + distance - offset.current;
        if (blocked() || !space || (remaining > 0 ? space.right : space.left) + .5 < Math.abs(remaining)) { stop(); return; }
        nextCheck = time + 150;
      }
      const progress = Math.max(0, Math.min(1, (time - begin) / duration));
      offset.current = start + distance * progress;
      stage.style.transform = offset.current ? "translateX(" + offset.current + "px)" : "";
      if (progress < 1) frame = requestAnimationFrame(move);
      else stop();
    };
    frame = requestAnimationFrame(move);
    return () => cancelAnimationFrame(frame);
  }, [ref, view, walking, paused, dragging, resting]);
}
