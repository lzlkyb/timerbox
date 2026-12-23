/**
 * 盒仔玥玥的落点规则：每页一个位置（左上角像素坐标），默认值按页面不同，
 * 拖动后按页记忆、限制在窗口内、靠边吸附。这里全是纯函数，不碰 DOM 和 React。
 *
 * 约定：
 * - 「坐标」指舞台（.pet-stage）左上角在视口中的位置，单位 px；
 * - 计划页默认落在概览卡的锚定插槽里（不走坐标），只有被拖过才记录坐标；
 * - 其余页面默认停在右下角：页脚上方 8px、右缘 8px，避开右上角的按钮与内容头部。
 */

export const PET_SPOT_KEY = "timerbox.pet.spot.v1";

/** 视口尺寸（测试环境里 innerWidth 可能缺省，给个常见窗口值兜底） */
export function viewportSize(): { w: number; h: number } {
  if (typeof window === "undefined") return { w: 1280, h: 800 };
  const w = window.innerWidth || 1280;
  const h = window.innerHeight || 800;
  return { w, h };
}

interface PetChrome { top: number; footer: number; sidebar?: number }

/** 以当前壳体的实际边界为准，窄窗手动展开时侧栏宽度也会变化。 */
export function chromeHeight(): PetChrome {
  if (typeof document === "undefined") return { top: 0, footer: 0 };
  return {
    top: document.querySelector(".shell-topbar, .topbar")?.getBoundingClientRect().height ?? 0,
    sidebar: document.querySelector(".app-sidebar")?.getBoundingClientRect().right ?? 0,
    footer: document.querySelector(".app-footer")?.getBoundingClientRect().height ?? 0,
  };
}

/** 舞台尺寸按 pet.css 的三个断点：默认 / 窄窗（≤900）/ 更窄（≤580） */
export function petStageSize(viewportWidth: number): { w: number; h: number } {
  if (viewportWidth <= 580) return { w: 150, h: 122 };
  if (viewportWidth <= 900) return { w: 190, h: 150 };
  return { w: 240, h: 186 };
}

/** 可用区域：顶栏下沿、页脚上沿各留 8px，左右各留 8px；都按舞台整块算 */
export interface PetBounds {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export function petBounds(viewport: { w: number; h: number }, chrome: PetChrome, size: { w: number; h: number }): PetBounds {
  const margin = 8;
  const left = (chrome.sidebar ?? 0) + margin;
  const top = Math.max(0, chrome.top) + margin;
  const right = Math.max(left, viewport.w - margin - size.w);
  const bottom = Math.max(top, viewport.h - Math.max(0, chrome.footer) - margin - size.h);
  return { left, top, right, bottom };
}

/** 把坐标夹进可用区域：恢复记忆或窗口变小时都先过一遍 */
export function clampPetSpot(spot: { x: number; y: number }, bounds: PetBounds): { x: number; y: number } {
  return {
    x: Math.min(Math.max(Math.round(spot.x), bounds.left), bounds.right),
    y: Math.min(Math.max(Math.round(spot.y), bounds.top), bounds.bottom),
  };
}

/** 松手吸附：离左 / 右缘 24px 内就贴到边缘留 8px，避免停在难够到的位置 */
export function snapPetSpot(spot: { x: number; y: number }, bounds: PetBounds): { x: number; y: number } {
  const clamped = clampPetSpot(spot, bounds);
  const nearLeft = clamped.x - bounds.left <= 24;
  const nearRight = bounds.right - clamped.x <= 24;
  return {
    x: nearLeft ? bounds.left : nearRight ? bounds.right : clamped.x,
    y: clamped.y,
  };
}

/** 非计划页的默认落点：右下角（页脚上方留 8px，右缘留 8px） */
export function defaultPetSpot(viewport: { w: number; h: number }, chrome: { top: number; footer: number }): { x: number; y: number } {
  const size = petStageSize(viewport.w);
  const bounds = petBounds(viewport, chrome, size);
  return { x: bounds.right, y: bounds.bottom };
}

export type PetSpotMap = Record<string, { x: number; y: number }>;

/** 读记忆：坏数据、写不进（隐私模式）都当作没有记录，绝不让界面崩掉 */
export function readPetSpots(): PetSpotMap {
  try {
    const raw = localStorage.getItem(PET_SPOT_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: PetSpotMap = {};
    for (const [page, value] of Object.entries(parsed as Record<string, unknown>)) {
      const spot = value as { x?: unknown; y?: unknown } | null;
      if (spot && typeof spot.x === "number" && typeof spot.y === "number" && Number.isFinite(spot.x) && Number.isFinite(spot.y)) {
        out[page] = { x: spot.x, y: spot.y };
      }
    }
    return out;
  } catch {
    return {};
  }
}

export function writePetSpots(spots: PetSpotMap): void {
  try {
    if (Object.keys(spots).length === 0) localStorage.removeItem(PET_SPOT_KEY);
    else localStorage.setItem(PET_SPOT_KEY, JSON.stringify(spots));
  } catch {
    /* 写不进就只在本次会话生效 */
  }
}

/** 记住某一页的位置（返回新表，不修改入参） */
export function withPetSpot(spots: PetSpotMap, page: string, spot: { x: number; y: number }): PetSpotMap {
  return { ...spots, [page]: { x: Math.round(spot.x), y: Math.round(spot.y) } };
}

/** 该页默认位置：计划页有记录用记录，没有记录返回 null 表示走卡内锚定插槽 */
export function savedPetSpot(spots: PetSpotMap, page: string): { x: number; y: number } | null {
  return Object.prototype.hasOwnProperty.call(spots, page) ? spots[page] : null;
}

/** 已自定义的页面数（设置页用来显示「已自定义 N 个页面」） */
export function customPetPages(spots: PetSpotMap): number {
  return Object.keys(spots).length;
}
