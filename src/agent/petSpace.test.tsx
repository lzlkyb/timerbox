import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import PetStage from "./PetStage";
import { petStageSize } from "./petLayout";
import { findPetPlace } from "./petSpace";
import { approachDistance } from "./petRoam";

const area = { left: 200, right: 1280, top: 52, bottom: 800 };
const size = petStageSize(1280);
const sidebar = { left: 10, right: 189, top: 380, bottom: 735 };
const accounts = { ...area, left: 221, right: 1259, bottom: 269 };

describe("跨页自动落点", () => {
  it("短列表保留完整舞台和右下角默认点，手动位置优先且只在被挡住时让开", () => {
    const spot = { x: 300, y: 340 };
    expect(findPetPlace(area, [accounts], size, null, sidebar)).toMatchObject({ x: 988, y: 604, ...size, left: 780, right: 0 });
    expect(findPetPlace(area, [accounts], size, spot, sidebar)).toMatchObject({ ...spot, manual: true });
    expect(findPetPlace(area, [area], size, spot, sidebar)).toMatchObject({ x: 18, y: 508, figure: 163, h: 219, manual: false });
    expect(findPetPlace(area, [accounts], size, spot, sidebar)).toMatchObject({ x: 300, y: 340 });
  });

  it("整页表单只用外侧空白，折叠侧栏和窄窗都不足时隐藏", () => {
    const settings = { ...area, left: 296, right: 1184, bottom: 1300 };
    expect(findPetPlace(area, [settings], size, null)).toMatchObject({ x: 1192, figure: 80, w: 80, h: 136 });
    expect(findPetPlace(area, [area], size, null, { ...sidebar, right: 49 }, true)).toBeNull();
    expect(findPetPlace(area, [area], size, null, { ...sidebar, top: 650 })).toBeNull();
  });

  it("折叠栏只作最后备用，最窄时保留 40px 热区与两端各 8px 间距", () => {
    const slot = { left: 8, right: 48, top: 350, bottom: 406 };
    expect(findPetPlace(area, [area], size, null, slot, true)).toMatchObject({ x: 8, y: 358, w: 40, h: 40, figure: 40, left: 0, right: 0 });
    expect(findPetPlace(area, [area], size, null, { ...slot, top: 351 }, true)).toBeNull();
    expect(findPetPlace(area, [area, slot], size, null, slot, true)).toBeNull();
    expect(findPetPlace(area, [accounts], size, null, slot, true)).toMatchObject({ ...size, x: 988 });
  });

  it("折叠栏按偏好利用纵向空间，避开临时遮挡且不横向走动", () => {
    const slot = { left: 8, right: 48, top: 200, bottom: 400 };
    for (const [scale, height] of [[.75, 48], [1, 64], [1.2, 76]]) {
      expect(findPetPlace(area, [area], petStageSize(720, scale), null, slot, true, scale))
        .toMatchObject({ x: 8, y: 300 - height / 2, w: 40, h: height, figure: height, left: 0, right: 0 });
    }
    const block = { ...slot, top: 274 };
    expect(findPetPlace(area, [area, block], size, null, slot, true)).toMatchObject({ y: 208, h: 58 });
    expect(findPetPlace(area, [area, { ...block, top: 255 }], size, null, slot, true)).toBeNull();
  });

  it("识别标题下的登录卡两侧及相邻内容间隙，不跨过卡片漫步", () => {
    const login = { left: 505, right: 975, top: 144, bottom: 850 };
    const place = findPetPlace(area, [{ ...accounts, bottom: 110 }, login], size, null)!;
    expect(place).toMatchObject({ ...size, x: 988, left: 5 });
    expect(place.x - place.left).toBe(login.right + 8);
    expect(findPetPlace(area, [accounts, { ...area, top: 410 }], size, null)).toMatchObject({ y: 277, figure: 125 });
  });

  it("向内容方向最多靠近 24px，目标侧不足不反向走", () => {
    expect(approachDistance({ left: 160, right: 0 }, false)).toBe(-24);
    expect(approachDistance({ left: 0, right: 16.5 }, true)).toBe(16);
    expect(approachDistance({ left: 10, right: 80 }, false)).toBe(0);
    expect(approachDistance(null, true)).toBe(0);
  });
});

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
describe("悬浮舞台重新测量", () => {
  let host: HTMLElement, shell: HTMLElement, root: Root;
  let content: DOMRect, directory: DOMRect;
  const moved = vi.fn();
  const open = vi.fn();
  const render = (approach = false, scale = 1, spot?: { x: number; y: number }, cue?: "walk") => {
    act(() => root.render(<PetStage view="settings" floating state="idle" status="陪伴" approach={approach} cue={cue}
      scale={scale} spot={spot} onGreet={vi.fn()} onOpen={open} onMove={moved}><span /></PetStage>));
    return host.querySelector<HTMLButtonElement>(".pet-stage")!;
  };
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    host = document.body.appendChild(document.createElement("div"));
    host.className = "app";
    host.innerHTML = '<aside class="app-sidebar"><div class="settings-sidebar-mode"><nav class="settings-directory"></nav></div></aside>' +
      '<main class="shell-main"><div class="workspace"><section class="secondary"><form></form></section></div><div class="pet-dock"></div></main>';
    shell = host.querySelector("main")!;
    root = createRoot(host.querySelector(".pet-dock")!);
    content = new DOMRect(210, 60, 800, 210);
    directory = new DOMRect(10, 160, 179, 220);
    vi.spyOn(shell, "getBoundingClientRect").mockReturnValue(new DOMRect(200, 52, 824, 716));
    vi.spyOn(host.querySelector("form")!, "getBoundingClientRect").mockImplementation(() => content);
    vi.spyOn(host.querySelector("nav")!, "getBoundingClientRect").mockImplementation(() => directory);
    vi.spyOn(host.querySelector(".settings-sidebar-mode")!, "getBoundingClientRect").mockReturnValue(new DOMRect(10, 52, 179, 660));
  });
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("滚动避让、侧栏空间耗尽隐藏、缩放后恢复原坐标，不写记忆", () => {
    const spot = { x: 300, y: 350 };
    const stage = render(false, 1, spot);
    expect(stage.style.left).toBe("300px");
    content = new DOMRect(210, -30, 800, 910);
    act(() => { shell.dispatchEvent(new Event("scroll")); });
    expect(stage.dataset.compact).toBe("above");
    expect(stage.style.left).toBe("18px");
    directory = new DOMRect(10, 160, 179, 540);
    act(() => { window.dispatchEvent(new Event("resize")); });
    expect(stage.dataset.noSpace).toBe("true");
    content = new DOMRect(210, -300, 800, 500);
    render(false, 1.2, spot);
    expect(stage.dataset.noSpace).toBeUndefined();
    expect([stage.style.left, stage.style.top, stage.style.height]).toEqual(["300px", "350px", "226px"]);
    expect(moved).not.toHaveBeenCalled();
  });

  it("720×560 设置折叠栏可点击，搜索结果撑满后隐藏，清空后恢复", async () => {
    vi.stubGlobal("innerWidth", 720);
    vi.stubGlobal("innerHeight", 560);
    host.classList.add("sidebar-collapsed");
    vi.mocked(shell.getBoundingClientRect).mockReturnValue(new DOMRect(56, 52, 664, 508));
    const slot = vi.mocked(host.querySelector(".settings-sidebar-mode")!.getBoundingClientRect);
    slot.mockReturnValue(new DOMRect(7, 52, 41, 453));
    directory = new DOMRect(7, 138, 41, 206);
    content = new DOMRect(69, 60, 638, 820);
    const stage = render();
    expect(stage.dataset.compact).toBe("alone");
    expect(stage.dataset.rail).toBe("true");
    expect([stage.style.width, stage.style.height]).toEqual(["40px", "64px"]);
    expect(stage.style.getPropertyValue("--floating-pet-size")).toBe("64px");
    expect(parseFloat(stage.style.top)).toBeGreaterThanOrEqual(directory.bottom + 8);
    expect(parseFloat(stage.style.top) + 64).toBeLessThanOrEqual(505 - 8);
    act(() => stage.querySelector<HTMLElement>(".pet-character")!.click());
    expect(open).toHaveBeenCalledOnce();
    render(false, 1.2);
    expect(stage.style.height).toBe("76px");
    expect(moved).not.toHaveBeenCalled();
    const nav = host.querySelector("nav")!;
    await act(async () => {
      host.classList.remove("sidebar-collapsed");
      slot.mockReturnValue(new DOMRect(10, 52, 179, 453));
      vi.mocked(shell.getBoundingClientRect).mockReturnValue(new DOMRect(200, 52, 520, 508));
      content = new DOMRect(213, 60, 494, 820);
      directory = new DOMRect(10, 150, 179, 355);
      nav.appendChild(document.createElement("button"));
    });
    expect(stage.dataset.noSpace).toBe("true");
    expect(stage.dataset.rail).toBeUndefined();
    await act(async () => { directory.height = 190; nav.replaceChildren(); });
    expect(stage.dataset.noSpace).toBeUndefined();
    expect(parseFloat(stage.style.top)).toBeGreaterThanOrEqual(directory.bottom + 8);
  });

  it("靠近后停住，重新测量不会叠加位移，表单挤占通道立即收回", () => {
    const stage = render(true);
    act(() => vi.advanceTimersByTime(520));
    expect(stage.style.transform).toBe("translateX(-24px)");
    act(() => { shell.dispatchEvent(new Event("scroll")); vi.advanceTimersByTime(1000); });
    expect(stage.style.transform).toBe("translateX(-24px)");
    content = new DOMRect(210, 60, 800, 880);
    act(() => { shell.dispatchEvent(new Event("scroll")); });
    expect(stage.style.transform).toBe("");
    expect(moved).not.toHaveBeenCalled();
  });

  it("输入中不靠近，也不转移焦点", () => {
    const input = host.querySelector("form")!.appendChild(document.createElement("input"));
    input.focus();
    const stage = render(true);
    act(() => vi.advanceTimersByTime(600));
    expect(stage.style.transform).toBe("");
    expect(document.activeElement).toBe(input);
  });

  it("漫步期间只测实际内容，表单扩展时收回旧位移并取消后续帧", () => {
    let resize!: () => void;
    vi.stubGlobal("ResizeObserver", class {
      constructor(private callback: () => void) {}
      observe(el: Element) { if (el.matches("form")) resize = this.callback; }
      disconnect() {}
    });
    const stage = render();
    const readStage = vi.spyOn(stage, "getBoundingClientRect");
    const readBody = vi.spyOn(stage.querySelector(".pet-character")!, "getBoundingClientRect");
    render(false, 1, undefined, "walk");
    act(() => vi.advanceTimersByTime(500));
    expect(stage.style.transform).toContain("translateX(-");
    content = new DOMRect(210, 60, 800, 880);
    act(() => resize());
    expect(stage.style.transform).toBe("");
    act(() => vi.advanceTimersByTime(2000));
    expect(stage.style.transform).toBe("");
    expect(readStage).not.toHaveBeenCalled();
    expect(readBody).not.toHaveBeenCalled();
  });
});
