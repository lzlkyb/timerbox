import { useLayoutEffect, useState, type RefObject } from "react";
import { clampPetSpot, petStageSize, viewportSize, type PetBounds as Box } from "./petLayout";

type Spot = { x: number; y: number };
export type PetPlace = Spot & {
  w: number; h: number; figure: number;
  left: number; right: number; // 从落点可连续走到的距离，包含整块提示区的避让
  manual: boolean;
  towardRight: boolean;
};

const GAP = 8;
const MIN_FIGURE = 78;
const MINI = 40;
const BUBBLE = 56;

function contains(a: Box, b: Box) {
  return a.left <= b.left && a.top <= b.top && a.right >= b.right && a.bottom >= b.bottom;
}

/** 保留障碍四周连续的空矩形。左右通道可跨过多行，下面的空白也可横向漫步。 */
function spaces(area: Box, blocks: Box[], minimum = MIN_FIGURE + GAP * 2) {
  let free = [area];
  for (const b of blocks) {
    if (b.right <= b.left || b.bottom <= b.top) continue;
    const next: Box[] = [];
    const add = (r: Box) => {
      if (Math.min(r.right - r.left, r.bottom - r.top) >= minimum && !next.some(a => contains(a, r))) next.push(r);
    };
    for (const r of free) {
      if (b.right <= r.left || b.left >= r.right || b.bottom <= r.top || b.top >= r.bottom) { add(r); continue; }
      add({ ...r, top: b.bottom });
      add({ ...r, left: b.right });
      add({ ...r, right: b.left });
      add({ ...r, bottom: b.top });
    }
    free = next;
  }
  return free;
}

export function findPetPlace(area: Box, blocks: Box[], size: { w: number; h: number }, spot: Spot | null, sidebar?: Box, collapsed = false, scale = 1): PetPlace | null {
  const saved = spot && clampPetSpot(spot, { left: area.left + GAP, top: area.top + GAP,
    right: area.right - GAP - size.w, bottom: area.bottom - GAP - size.h });
  const free = spaces(area, blocks);
  if (sidebar && !collapsed) free.push(...spaces(sidebar, blocks));
  const center = (area.left + area.right) / 2;
  let best: PetPlace | null = null;
  for (const r of free) {
    const left = Math.ceil(r.left + GAP), right = Math.floor(r.right - GAP);
    const top = Math.ceil(r.top + GAP), bottom = Math.floor(r.bottom - GAP);
    const figure = Math.min(size.h, right - left, bottom - top);
    if (figure < MIN_FIGURE) continue;
    if (saved && saved.x >= left && saved.y >= top && saved.x + size.w <= right && saved.y + size.h <= bottom) {
      return { ...saved, ...size, figure: size.h, manual: true, left: saved.x - left, right: right - saved.x - size.w,
        towardRight: saved.x + size.w - size.h / 2 < center };
    }
    // 窄边栏改为上下排列。提示出现/消失都不改变人物基准位置。
    const widthWithSpeech = figure + size.w - size.h;
    const wide = right - left >= widthWithSpeech;
    const w = wide ? widthWithSpeech : figure;
    const h = !wide && bottom - top >= figure + BUBBLE ? figure + BUBBLE : figure;
    const towardRight = r.right <= center;
    const x = towardRight ? left : right - w;
    const place = { x, y: bottom - h, w, h, figure, manual: false, towardRight, left: x - left, right: right - x - w };
    if (!best || figure > best.figure || (figure === best.figure && w > best.w)) best = place;
  }
  // 折叠栏已有水平内边距。用纵向余量放大人物，热区仍限于图标宽度，不在这里漫步。
  if (best || !collapsed || !sidebar || sidebar.right - sidebar.left < MINI || sidebar.bottom - sidebar.top < MINI + GAP * 2) return best;
  for (const r of spaces(sidebar, blocks, MINI)) {
    const h = Math.floor(Math.min(64 * scale, r.bottom - r.top - GAP * 2));
    if (h < MINI || (best && h <= best.h)) continue;
    const x = (r.left + r.right - MINI) / 2;
    const y = (r.top + r.bottom - h) / 2;
    best = { x, y, w: MINI, h, figure: h, left: 0, right: 0, manual: false, towardRight: true };
  }
  return best;
}

/** 只测页面的一级内容块，不读人物、视频或正在移动的舞台。 */
export function usePetSpace(ref: RefObject<HTMLElement | null>, view: string, enabled: boolean, scale: number, spot: Spot | null) {
  const [place, setPlace] = useState<PetPlace | null>();
  useLayoutEffect(() => {
    const shell = enabled && ref.current?.closest<HTMLElement>(".shell-main");
    if (!shell) { setPlace(undefined); return; }
    const workspace = shell.querySelector(":scope > .workspace");
    if (!workspace) { setPlace(null); return; }
    const app = shell.closest(".app");
    const side = app?.querySelector(".app-sidebar");
    const gap = side?.querySelector(".sidebar-spacer, .settings-sidebar-mode");
    const directory = gap?.querySelector(".settings-directory");
    let blocks: Element[] = [];
    const measure = () => {
      const viewport = viewportSize();
      const bounds = shell.getBoundingClientRect();
      const area = { left: Math.max(0, bounds.left), top: Math.max(0, bounds.top),
        right: Math.min(viewport.w, bounds.right), bottom: Math.min(viewport.h, bounds.bottom) };
      const slot = gap?.getBoundingClientRect();
      const sidebar = slot && { left: Math.max(0, slot.left), right: Math.min(area.left, slot.right),
        top: Math.max(area.top, directory?.getBoundingClientRect().bottom ?? slot.top), bottom: Math.min(area.bottom, slot.bottom) };
      const next = findPetPlace(area, blocks.map(el => el.getBoundingClientRect()), petStageSize(viewport.w, scale), spot,
        sidebar, app?.classList.contains("sidebar-collapsed"), scale);
      setPlace(old => old && next && (Object.keys(next) as (keyof PetPlace)[]).every(k => old[k] === next[k]) ? old : next);
    };
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    const changes = new MutationObserver(() => refresh());
    const refresh = () => {
      changes.disconnect();
      changes.observe(workspace, { childList: true });
      if (app) changes.observe(app, { childList: true, attributes: true, attributeFilter: ["class"] });
      if (directory) changes.observe(directory, { childList: true });
      blocks = Array.from(workspace.children).filter(el => !el.hasAttribute("hidden")).flatMap(el => {
        // 云端登录卡比标题窄很多，按实际卡片边缘留出两侧。列表内部的空白仍属于列表。
        if (!el.matches("section.secondary")) return [el];
        changes.observe(el, { childList: true });
        // 设置分类通过 hidden 切换，保留零尺寸节点的尺寸监听。
        const children = Array.from(el.children);
        return children.length ? children : [el];
      });
      app?.querySelectorAll(":scope > .toast, :scope > .upgrade-welcome").forEach(el => blocks.push(el));
      resize?.disconnect();
      for (const el of [shell, workspace, gap, directory, ...blocks]) if (el) resize?.observe(el);
      measure();
    };
    refresh();
    window.addEventListener("resize", measure);
    shell.addEventListener("scroll", measure);
    side?.addEventListener("scroll", measure);
    return () => {
      changes.disconnect();
      resize?.disconnect();
      window.removeEventListener("resize", measure);
      shell.removeEventListener("scroll", measure);
      side?.removeEventListener("scroll", measure);
    };
  }, [ref, view, enabled, scale, spot]);
  return enabled ? place : undefined;
}
