import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import Yue from "./Yue";
import { dispatch, resetPet } from "./petStore";
import { PET_STATE_CLIP, PET_EXTRA_CLIP, PET_STATE_MIN_MS } from "../api/agent";
import { PET_FLASH_MS } from "./petState";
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
  it("19 个基础动作素材齐全，新增动作独立加载", () => {
    const clips = [...Object.values(PET_STATE_CLIP), ...Object.values(PET_EXTRA_CLIP)];
    expect(Object.keys(PET_VIDEOS)).toEqual(expect.arrayContaining([...clips.map(c => c.sheet), "point-guide"]));
    expect(new Set(Object.values(PET_VIDEOS)).size).toBe(Object.keys(PET_VIDEOS).length);
    for (const ms of [...Object.values(PET_STATE_MIN_MS), ...Object.values(PET_FLASH_MS)]) {
      expect(ms).toBeGreaterThanOrEqual(4000);
    }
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
    act(() => { dispatch({ type: "tick", now: Date.now() + 300001 }); });
    const art = mountYue();
    expect(art.dataset.act).toBe("sleep");
    expect(art.dataset.sheet).toBe("sleep");
  });

  it("窗口收起时释放视频，恢复后继续展示当前业务状态", () => {
    const art = mountYue();
    const visibility = (paused: boolean) => act(() => {
      document.documentElement.toggleAttribute("data-panel-paused", paused);
      document.dispatchEvent(new Event("timerbox:panel-activity"));
    });
    visibility(true);
    act(() => dispatch({ type: "enter", state: "executing", now: Date.now() }));
    expect(art.querySelector("video")).toBeNull();
    expect(art.querySelector("img")).toBeTruthy();
    visibility(false);
    expect(art.querySelector("video")?.getAttribute("src")).toBe(PET_VIDEOS["working-loop"]);
  });

  it("整帧只采集一次，每个像素读取同一帧下半幅的透明度", () => {
    const data = new Uint8ClampedArray(320 * 640 * 4);
    data.set([177, 63, 58, 255]);
    data[320 * 320 * 4] = 91;
    const ctx = { drawImage: vi.fn(), getImageData: () => ({ data }), putImageData: vi.fn() };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(ctx as unknown as CanvasRenderingContext2D);
    const art = mountYue();
    const video = art.querySelector("video")!;
    Object.defineProperties(video, { readyState: { value: 4 }, videoWidth: { value: 512 } });
    vi.spyOn(video, "play").mockImplementation(() => new Promise<void>(() => {}));
    act(() => video.dispatchEvent(new Event("canplay")));
    expect(ctx.drawImage).toHaveBeenCalledExactlyOnceWith(video, 0, 0, 320, 640);
    expect(Array.from(data.slice(0, 4))).toEqual([177, 63, 58, 91]);
    expect(ctx.putImageData).toHaveBeenCalledExactlyOnceWith({ data }, 0, 0, 0, 0, 320, 320);
    expect(art.querySelector("img")).toBeNull();
    act(() => video.dispatchEvent(new Event("error")));
    expect(art.querySelector("img")).toBeTruthy();
  });

  it("快速切回时忽略过期片段，解码失败保留静态图", () => {
    const art = mountYue();
    const old = art.querySelector("video")!;
    mountYue({ social: "thanks" });
    const thanks = art.querySelector("video")!;
    mountYue();
    act(() => thanks.dispatchEvent(new Event("canplay")));
    const current = art.querySelector("video")!;
    expect(current).not.toBe(old);
    expect(current.getAttribute("src")).toBe(PET_VIDEOS["idle-loop"]);
    act(() => current.dispatchEvent(new Event("error")));
    expect(art.querySelector("img")).toBeTruthy();
    expect(art.querySelector("[data-front]")).toBeNull();
  });

  it("暂停时只显示待机静态图", () => {
    const art = mountYue({ paused: true });
    expect(art.dataset.still).toBe("true");
    expect(art.querySelector("video")).toBeNull();
    expect(art.dataset.sheet).toBe("idle-loop");
  });
});
