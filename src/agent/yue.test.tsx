import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import Yue from "./Yue";
import { dispatch, resetPet } from "./petStore";
import { PET_VIDEOS } from "./petClips";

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
  return host.querySelector<HTMLElement>(".yue-art")!;
}

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  resetPet(Date.now());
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

describe("Yue 状态视频", () => {
  it("19 个动作素材齐全", () => {
    expect(Object.keys(PET_VIDEOS)).toHaveLength(19);
  });

  it("待机播 idle-loop 视频，不叠眼睛层", () => {
    const art = mountYue();
    expect(art.dataset.act).toBe("idle");
    expect(art.dataset.sheet).toBe("idle-loop");
    expect(art.querySelector("video")?.getAttribute("src")).toBe(PET_VIDEOS["idle-loop"]);
    expect(art.querySelector(".yue-layer")).toBeNull();
  });

  it("说话播 talk-loop，思考播 think-read", () => {
    act(() => { dispatch({ type: "enter", state: "speaking", now: Date.now() }); });
    expect(mountYue().dataset.sheet).toBe("talk-loop");
    act(() => { dispatch({ type: "enter", state: "thinking", now: Date.now() }); });
    expect(mountYue().dataset.sheet).toBe("think-read");
  });

  it("look 彩蛋播 look-user，摸头与 thanks 播 celebrate", () => {
    act(() => { dispatch({ type: "cue", cue: "look", now: Date.now() }); });
    expect(mountYue().dataset.sheet).toBe("look-user");
    resetPet(Date.now());
    act(() => { dispatch({ type: "reaction", kind: "pat", now: Date.now() }); });
    const art = mountYue();
    expect(art.dataset.act).toBe("pat");
    expect(art.dataset.sheet).toBe("celebrate");
    expect(mountYue({ portrait: true, social: "thanks" }).dataset.sheet).toBe("celebrate");
  });

  it("招呼播 greet-wave，睡觉播 sleep", () => {
    act(() => { dispatch({ type: "greet", greeting: "greet", now: Date.now() }); });
    expect(mountYue().dataset.sheet).toBe("greet-wave");
    act(() => { dispatch({ type: "tick", now: Date.now() + 200000 }); });
    const art = mountYue();
    expect(art.dataset.act).toBe("sleep");
    expect(art.dataset.sheet).toBe("sleep");
  });

  it("暂停时静止在 idle 首帧", () => {
    const art = mountYue({ paused: true });
    expect(art.dataset.still).toBe("true");
    expect(art.dataset.sheet).toBe("idle-loop");
  });
});
