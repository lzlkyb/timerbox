import { afterEach, describe, expect, it } from "vitest";
import {
  clampPetSpot, customPetPages, defaultPetSpot, PET_SPOT_KEY, petBounds, petStageSize, readPetSpots, savedPetSpot,
  snapPetSpot, withPetSpot, writePetSpots,
} from "./petLayout";

afterEach(() => {
  localStorage.clear();
});

describe("petStageSize", () => {
  it("按窗口宽度为人物和提示栏留位", () => {
    expect(petStageSize(1280)).toEqual({ w: 284, h: 188 });
    expect(petStageSize(900)).toEqual({ w: 240, h: 144 });
    expect(petStageSize(580)).toEqual({ w: 208, h: 112 });
    expect(petStageSize(720, 0.75)).toEqual({ w: 204, h: 108 });
    expect(petStageSize(1280, 1.2)).toEqual({ w: 322, h: 226 });
  });
});

describe("defaultPetSpot", () => {
  it("默认落在右下角：页脚上方 8px、右缘 8px，不压顶栏", () => {
    const viewport = { w: 1280, h: 900 };
    const chrome = { top: 56, footer: 38 };
    const spot = defaultPetSpot(viewport, chrome);
    expect(spot).toEqual({ x: 988, y: 666 });
    // 落点整个矩形都在可用区域内
    const bounds = petBounds(viewport, chrome, { w: 284, h: 188 });
    expect(spot.x).toBe(bounds.right);
    expect(spot.y).toBe(bounds.bottom);
  });
});

describe("clampPetSpot", () => {
  const bounds = { left: 8, top: 64, right: 1032, bottom: 668 };

  it("展开侧栏后旧位置不会盖住导航和窗口控件", () => {
    const expanded = petBounds({ w: 980, h: 760 }, { sidebar: 200, top: 52, footer: 0 }, petStageSize(980));
    expect(clampPetSpot({ x: 64, y: 8 }, expanded)).toEqual({ x: 208, y: 60 });
  });

  it("越界的坐标会被拉回可用区域", () => {
    expect(clampPetSpot({ x: -50, y: -20 }, bounds)).toEqual({ x: 8, y: 64 });
    expect(clampPetSpot({ x: 5000, y: 5000 }, bounds)).toEqual({ x: 1032, y: 668 });
    expect(clampPetSpot({ x: 500, y: 300 }, bounds)).toEqual({ x: 500, y: 300 });
  });

  it("可用区比舞台还窄时收成左 / 上边界，不会出现 right < left", () => {
    const tiny = petBounds({ w: 120, h: 100 }, { top: 56, footer: 38 }, { w: 240, h: 186 });
    expect(tiny.right).toBeGreaterThanOrEqual(tiny.left);
    expect(tiny.bottom).toBeGreaterThanOrEqual(tiny.top);
    expect(clampPetSpot({ x: 999, y: 999 }, tiny)).toEqual({ x: tiny.left, y: tiny.top });
  });
});

describe("snapPetSpot", () => {
  const bounds = { left: 8, top: 64, right: 1032, bottom: 668 };

  it("离左 / 右缘 24px 内吸附到边缘，中间不动，且先做范围限制", () => {
    expect(snapPetSpot({ x: 20, y: 300 }, bounds)).toEqual({ x: 8, y: 300 });
    expect(snapPetSpot({ x: 1020, y: 300 }, bounds)).toEqual({ x: 1032, y: 300 });
    expect(snapPetSpot({ x: 500, y: 300 }, bounds)).toEqual({ x: 500, y: 300 });
    expect(snapPetSpot({ x: -100, y: 9999 }, bounds)).toEqual({ x: 8, y: 668 });
  });
});

describe("位置记忆", () => {
  it("按页分别存与读：没记过的页返回 null，各自互不影响", () => {
    let spots = readPetSpots();
    expect(spots).toEqual({});
    expect(savedPetSpot(spots, "accounts")).toBeNull();

    spots = withPetSpot(spots, "accounts", { x: 400, y: 300 });
    spots = withPetSpot(spots, "logs", { x: 600, y: 500.6 });
    writePetSpots(spots);

    expect(savedPetSpot(spots, "accounts")).toEqual({ x: 400, y: 300 });
    expect(savedPetSpot(spots, "logs")).toEqual({ x: 600, y: 501 });
    expect(savedPetSpot(spots, "plan")).toBeNull();
    expect(customPetPages(spots)).toBe(2);
  });

  it("写进去的能读回来，空表会清掉这个 key", () => {
    writePetSpots({ accounts: { x: 10, y: 20 } });
    expect(readPetSpots()).toEqual({ accounts: { x: 10, y: 20 } });
    expect(customPetPages(readPetSpots())).toBe(1);

    writePetSpots({});
    expect(localStorage.getItem(PET_SPOT_KEY)).toBeNull();
    expect(readPetSpots()).toEqual({});
  });

  it("坏数据当作没有记录，不抛错", () => {
    localStorage.setItem(PET_SPOT_KEY, "{oops");
    expect(readPetSpots()).toEqual({});
    localStorage.setItem(PET_SPOT_KEY, JSON.stringify({ accounts: { x: "10", y: 20 }, logs: { x: 1, y: NaN }, plan: { x: 5, y: 6 } }));
    expect(readPetSpots()).toEqual({ plan: { x: 5, y: 6 } });
    localStorage.setItem(PET_SPOT_KEY, "null");
    expect(readPetSpots()).toEqual({});
  });

  it("withPetSpot 不修改入参（返回新表）", () => {
    const before = { accounts: { x: 1, y: 2 } };
    const after = withPetSpot(before, "logs", { x: 3, y: 4 });
    expect(before).toEqual({ accounts: { x: 1, y: 2 } });
    expect(after).toEqual({ accounts: { x: 1, y: 2 }, logs: { x: 3, y: 4 } });
  });
});
