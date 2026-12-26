import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import Yue from "./Yue";
import PetStageLive from "./PetStageLive";
import { saveLocalPreferences } from "./localPreferences";
import { dispatch, resetPet, trackPetActivity } from "./petStore";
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
  it.each([true, false])("待办在空闲八秒后播放提醒卡，仅在未打断时接续指引，打断=%s", interrupted => {
    saveLocalPreferences({ proactiveReminders: true });
    act(() => root.render(<PetStageLive view="plan" pending={["「签到」需要重新授权"]} onGreet={() => {}} onOpen={() => {}}>
      <Yue paused={false}/></PetStageLive>));
    const art = host.querySelector<HTMLElement>(".yue-art")!;
    act(() => { vi.advanceTimersByTime(8000); });
    expect(art.dataset.sheet).toBe("notice-card");
    expect(host.querySelector(".pet-speech.is-on")?.textContent).toContain("需要重新授权");
    if (interrupted) act(() => dispatch({ type: "activity", now: Date.now() + 1 }));
    act(() => { vi.advanceTimersByTime(PET_STATE_MIN_MS.notice!); });
    expect(art.dataset.sheet).toBe(interrupted ? "idle-loop" : "point-guide");
    act(() => { vi.advanceTimersByTime(5000); });
    expect(host.querySelector(".pet-speech.is-on")).toBeNull();
  });

  it("当天初次启动才招手，之后的启动保持待机", () => {
    const art = mountYue();
    for (const expected of ["greet-wave", "idle-loop"]) {
      act(() => resetPet());
      const off = trackPetActivity();
      act(() => vi.advanceTimersByTime(2000));
      off();
      expect(art.dataset.sheet).toBe(expected);
    }
  });

  it("自主散步遇到输入框和键盘操作，等重新空闲后转身原路回家", () => {
    vi.spyOn(Math, "random").mockReturnValue(.5);
    act(() => root.render(<div className="pet-dock">
      <PetStageLive view="logs" floating onGreet={() => {}} onOpen={() => {}}><Yue paused={false}/></PetStageLive>
    </div>));
    const stage = host.querySelector<HTMLElement>(".pet-stage")!;
    const art = stage.querySelector<HTMLElement>(".yue-art")!;
    const box = stage.querySelector<HTMLElement>(".pet-character")!;
    vi.spyOn(stage.parentElement!, "getBoundingClientRect").mockReturnValue(new DOMRect(10, 10, 800, 200));
    vi.spyOn(box, "getBoundingClientRect").mockImplementation(() => {
      const shift = parseFloat(stage.style.transform.slice(11)) || 0;
      return new DOMRect(700 + shift, 40, 100, 100);
    });
    const advance = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
    advance(42000);
    expect(art.dataset.sheet).toBe("walk-left");
    advance(4000);
    expect(stage.style.transform).toBe("translateX(-170px)");
    const input = host.appendChild(document.createElement("input"));
    input.focus();
    advance(30000);
    expect(art.dataset.sheet).toBe("idle-loop");
    act(() => dispatch({ type: "activity", now: Date.now() }));
    input.blur();
    advance(14999);
    expect(art.dataset.sheet).toBe("idle-loop");
    advance(1);
    expect(art.dataset.sheet).toBe("turn");
    advance(3990);
    expect(stage.style.transform).toBe("translateX(-170px)");
    advance(100);
    expect(art.dataset.sheet).toBe("walk-right");
    advance(4000);
    expect(stage.style.transform).toBe("");
  });

  it("29 个动作都有独立视频", () => {
    const clips = [...Object.values(PET_STATE_CLIP), ...Object.values(PET_EXTRA_CLIP)];
    expect(Object.keys(PET_VIDEOS).sort()).toEqual([...clips.map(c => c.sheet), "point-guide", "walk-left", "walk-right", "turn", "jog", "rest"].sort());
    expect(Object.keys(PET_VIDEOS)).toHaveLength(29);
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

  it("入睡播完后循环趴卧，唤醒后恢复站姿", () => {
    act(() => { dispatch({ type: "greet", greeting: "greet", now: Date.now() }); });
    expect(mountYue().dataset.sheet).toBe("greet-wave");
    act(() => { dispatch({ type: "tick", now: Date.now() + 300001 }); });
    const art = mountYue();
    expect(art.dataset.act).toBe("sleep");
    expect(art.dataset.sheet).toBe("sleep");
    const sleep = art.querySelector("video")!;
    expect(sleep.loop).toBe(false);
    act(() => sleep.dispatchEvent(new Event("ended")));
    expect(art.dataset.sheet).toBe("rest");
    expect(art.querySelector("video")!.loop).toBe(true);
    act(() => dispatch({ type: "activity", now: Date.now() + 306000 }));
    expect(art.dataset.sheet).toBe("stretch");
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
