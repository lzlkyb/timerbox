import { useSyncExternalStore } from "react";
import {
  readPetSpots, writePetSpots, withPetSpot, customPetPages, type PetSpotMap,
} from "./petLayout";

/**
 * 各页的盒仔玥玥落点，放在组件外面共享：计划页的锚定实例与悬浮实例同时存在，
 * 一处拖动另一处切回来也得看到同一个位置。
 *
 * 记忆落在 localStorage（见 petLayout.PET_SPOT_KEY）。
 */
const stayUntil = new Map<string, number>();
export function recentlyDragged(page: string) { return Date.now() < (stayUntil.get(page) ?? 0); }

let spots: PetSpotMap = readPetSpots();
const listeners = new Set<() => void>();

function emit() {
  listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  // 重新挂载（换了测试 / 页面重载 / 别的标签页改过）时从存储重读一次
  if (listeners.size === 1) spots = readPetSpots();
  return () => {
    listeners.delete(listener);
  };
}

export function getPetSpots(): PetSpotMap {
  return spots;
}

/** 记住某一页的位置（松手时调用） */
export function setPetSpot(page: string, spot: { x: number; y: number }): void {
  stayUntil.set(page, Date.now() + 180000);
  spots = withPetSpot(spots, page, spot);
  writePetSpots(spots);
  emit();
}

/** 清空所有页的位置记忆：各页回到默认落点，计划页回到概览卡插槽 */
export function resetPetSpots(): void {
  stayUntil.clear();
  spots = {};
  writePetSpots(spots);
  emit();
}

export function petSpotCount(): number {
  return customPetPages(spots);
}

/** 订阅落点表：只有在拖动或复位时才变，不会每次渲染都生成新对象 */
export function usePetSpots(): PetSpotMap {
  return useSyncExternalStore(subscribe, getPetSpots, getPetSpots);
}
