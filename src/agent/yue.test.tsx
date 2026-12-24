import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import Yue from "./Yue";
import { dispatch, resetPet } from "./petStore";
import { PET_SHEETS } from "./petClips";
import gazeInline from "../assets/pet/eyes-look.png?inline";
import blinkInline from "../assets/pet/eyes-blink.png?inline";
import bodyInline from "../assets/pet/body-base.png?inline";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let host: HTMLDivElement;
let root: Root;

function mountYue(props: { paused?: boolean; portrait?: boolean; social?: string } = {}) {
  act(() => {
    root.render(
      <button type="button" className="pet-stage">
        <Yue paused={false} {...props} />
      </button>,
    );
  });
  const stage = host.querySelector<HTMLButtonElement>(".pet-stage")!;
  const art = host.querySelector<HTMLElement>(".yue-art")!;
  return { stage, art };
}

const sheetUrl = (sheet: string) => `url("${PET_SHEETS[sheet]}")`;
const inlineUrl = (src: string) => `url("${src}")`;

function fireMouse(el: Element, type: string, clientX = 0) {
  act(() => {
    el.dispatchEvent(new MouseEvent(type, { bubbles: type !== "mouseenter" && type !== "mouseleave", clientX }));
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  resetPet(Date.now());
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(() => ({
    left: 100, top: 100, width: 100, height: 100, right: 200, bottom: 200, x: 100, y: 100, toJSON() { return {}; },
  }) as DOMRect);
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.useRealTimers();
  resetPet(Date.now());
});

describe("Yue 眼神与悬停行为", () => {
  it("悬停时视线跟着鼠标左右移动，离开后立刻回正（不拖泥带水 210ms）", () => {
    const { stage, art } = mountYue();
    fireMouse(stage, "mouseenter", 180); // 右侧（stage 左100宽100，脸中线≈147）：看向画面右
    expect(art.dataset.look).toBe("1");
    const layer1 = art.querySelector<HTMLElement>(".yue-layer");
    expect(layer1?.style.backgroundImage).toBe(inlineUrl(gazeInline));
    expect(parseFloat(layer1?.style.backgroundPosition || "0")).toBeCloseTo(100 / 3, 3);

    fireMouse(stage, "mousemove", 108); // 鼠标移到脸中线左侧：应跟着看左
    expect(art.dataset.look).toBe("2");
    const layer2 = art.querySelector<HTMLElement>(".yue-layer");
    expect(layer2?.style.backgroundImage).toBe(inlineUrl(gazeInline));
    expect(parseFloat(layer2?.style.backgroundPosition || "0")).toBeCloseTo(200 / 3, 3);

    fireMouse(stage, "mouseleave");
    // 不拨动任何定时器，离开后应立即归零
    expect(art.dataset.look).toBe("0");
    expect(art.dataset.tilt).toBe("0");
    expect(art.querySelector(".yue-layer")).toBeNull();
  });

  it("离开 50ms 后马上重进不会被旧定时器清零，也不会因冷却而不歪头", () => {
    const { stage, art } = mountYue();
    fireMouse(stage, "mouseenter", 170);
    act(() => { vi.advanceTimersByTime(500); });
    expect(art.dataset.tilt).toBe("1");

    fireMouse(stage, "mouseleave");
    act(() => { vi.advanceTimersByTime(50); });
    fireMouse(stage, "mouseenter", 170);
    act(() => { vi.advanceTimersByTime(500); });
    expect(art.dataset.tilt).toBe("1");
  });

  it("悬停看右/看左只叠原生坐标的 eyes-look 眼层，不叠歪头层、不旋转整个人物", () => {
    const { stage, art } = mountYue();
    fireMouse(stage, "mouseenter", 180); // 看向画面右
    expect(art.dataset.look).toBe("1");
    expect(art.dataset.tilt).toBe("1");
    expect(art.style.backgroundImage).toBe(inlineUrl(bodyInline));
    expect(art.style.transform).toBe("");
    expect(art.hasAttribute("data-head")).toBe(false);
    expect(art.querySelector(".yue-head")).toBeNull();
    const eye1 = art.querySelector<HTMLElement>(".yue-layer");
    expect(eye1?.style.backgroundImage).toBe(inlineUrl(gazeInline));
    expect(parseFloat(eye1?.style.backgroundPosition || "0")).toBeCloseTo(100 / 3, 3);
    expect(eye1?.style.transform).toBe("");

    // 连续移动鼠标到左侧：切看左眼层，底图与人物坐标不变
    fireMouse(stage, "mousemove", 110);
    expect(art.dataset.look).toBe("2");
    const eye2 = art.querySelector<HTMLElement>(".yue-layer");
    expect(eye2?.style.backgroundImage).toBe(inlineUrl(gazeInline));
    expect(parseFloat(eye2?.style.backgroundPosition || "0")).toBeCloseTo(200 / 3, 3);
    expect(eye2?.style.transform).toBe("");

    // 停留超过 450ms 也不许关掉眼层或换回居中
    act(() => { vi.advanceTimersByTime(600); });
    expect(art.dataset.look).toBe("2");
    expect(parseFloat(art.querySelector<HTMLElement>(".yue-layer")?.style.backgroundPosition || "0")).toBeCloseTo(200 / 3, 3);

    fireMouse(stage, "mouseleave");
    expect(art.dataset.tilt).toBe("0");
    expect(art.querySelector(".yue-head")).toBeNull();
    expect(art.querySelector(".yue-layer")).toBeNull();
  });

  it("说话时保持站姿底图，不叠嘴型层或歪头层；暂停时也不叠", () => {
    act(() => { dispatch({ type: "enter", state: "speaking", now: Date.now() }); });
    const { art } = mountYue();
    expect(art.dataset.act).toBe("speaking");
    expect(art.querySelector(".yue-mouth")).toBeNull();
    expect(art.querySelector(".yue-head")).toBeNull();
    expect(art.style.backgroundImage).toBe(inlineUrl(bodyInline));

    const paused = mountYue({ paused: true });
    expect(paused.art.querySelector(".yue-mouth")).toBeNull();
  });

  it("状态机 look 彩蛋（靠近先看你一眼）播 look-user 整身表情序列而不是静态底图加眼球漂移", () => {
    act(() => { dispatch({ type: "cue", cue: "look", now: Date.now() }); });
    const { art } = mountYue();
    expect(art.dataset.act).toBe("look");
    expect(art.style.backgroundImage).toBe(sheetUrl("look-user"));
    expect(art.querySelector(".yue-layer")).toBeNull();
  });

  it("睡觉状态悬停不会歪头睁眼，保持闭眼层", () => {
    // 静默超过 180s 后状态机进入 sleeping
    act(() => {
      dispatch({ type: "tick", now: Date.now() + 200000 });
    });
    const { stage, art } = mountYue();
    expect(art.dataset.act).toBe("sleep");
    fireMouse(stage, "mouseenter", 170);
    act(() => { vi.advanceTimersByTime(700); });
    expect(art.dataset.tilt).toBe("0");
    const closed = art.querySelector<HTMLElement>(".yue-layer");
    expect(closed?.style.backgroundImage).toBe(inlineUrl(blinkInline));
    expect(parseFloat(closed?.style.backgroundPosition || "0")).toBeCloseTo(40, 5); // 6 帧表第 3 格 = 闭眼
  });

  it("摸头反应（reaction=pat）播 celebrate 庆祝素材而不是 bye-wave 告别挥手", () => {
    act(() => {
      dispatch({ type: "reaction", kind: "pat", now: Date.now() });
    });
    const { art } = mountYue();
    expect(art.dataset.act).toBe("pat");
    expect(art.style.backgroundImage).toBe(sheetUrl("celebrate"));
  });

  it("整身手势序列播完停在末帧，不在动作还没结束时跳回站姿底图", () => {
    const { art } = mountYue();
    act(() => {
      dispatch({ type: "greet", greeting: "greet", now: Date.now() });
    });
    expect(art.dataset.act).toBe("greet");
    // 挥手段落总时长约 1655ms；推进到 2000ms 时序列已播完、2300ms 的 greet 状态仍在
    act(() => { vi.advanceTimersByTime(2000); });
    expect(art.dataset.act).toBe("greet");
    expect(art.style.backgroundImage).toBe(sheetUrl("greet-wave"));
    expect(art.style.backgroundPosition).toBe("100% 0px");
  });

  it("社交 thanks 播 celebrate 而不是 bye-wave", () => {
    const { art } = mountYue({ portrait: true, social: "thanks" });
    expect(art.dataset.act).toBe("thanks");
    expect(art.style.backgroundImage).toBe(sheetUrl("celebrate"));
  });
});
