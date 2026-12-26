import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import PetVideo from "./PetVideo";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let host: HTMLDivElement;
let root: Root;
let side: number;
let resize: ResizeObserverCallback;
let resolution: EventTarget;
let nextFrame: () => void;
const disconnect = vi.fn();
const cancelFrame = vi.fn();
const putImageData = vi.fn();
const drawImage = vi.fn();
const measure = vi.fn(() => new DOMRect(0, 0, side, side));

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  side = 226;
  vi.stubGlobal("devicePixelRatio", 2);
  vi.stubGlobal("requestAnimationFrame", (cb: () => void) => { nextFrame = cb; return 7; });
  vi.stubGlobal("cancelAnimationFrame", cancelFrame);
  vi.stubGlobal("matchMedia", () => resolution = new EventTarget());
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: ResizeObserverCallback) { resize = callback; }
    observe() {}
    disconnect = disconnect;
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getBoundingClientRect").mockImplementation(measure);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
    return {
      drawImage, putImageData,
      getImageData: () => {
        const data = new Uint8ClampedArray(this.width * this.height * 4);
        data[data.length / 2] = 91;
        return { data };
      },
    } as unknown as CanvasRenderingContext2D;
  });
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

function render(clip = "idle", still = false) {
  act(() => root.render(<PetVideo src={clip + ".mp4"} clipKey={clip} loop still={still} />));
  return host.querySelector("video")!;
}

async function start(video: HTMLVideoElement) {
  Object.defineProperties(video, {
    readyState: { value: 4 }, videoWidth: { value: 512 }, paused: { value: false },
  });
  vi.spyOn(video, "play").mockResolvedValue();
  vi.spyOn(video, "pause").mockImplementation(() => {});
  await act(async () => { video.dispatchEvent(new Event("canplay")); });
}

function front() {
  return host.querySelector<HTMLCanvasElement>("canvas[data-front]")!;
}

it.each([[65, 1, 256], [226, 1.25, 283], [226, 2, 452], [226, 3, 512]])(
  "%ipx × %s 按 %ipx 合成，颜色与透明度取自同一张叠加图", async (css, dpr, size) => {
    side = css;
    vi.stubGlobal("devicePixelRatio", dpr);
    const video = render();
    await start(video);
    expect([front().width, front().height]).toEqual([size, size]);
    expect(drawImage).toHaveBeenLastCalledWith(video, 0, 0, size, size * 2);
    const [pixels, ...rect] = putImageData.mock.lastCall!;
    expect(rect).toEqual([0, 0, 0, 0, size, size]);
    expect(pixels.data[3]).toBe(91);
  },
);

it("窄栏复用唯一画布，新帧就绪时同步切换动作尺寸", async () => {
  await start(render("rest"));
  const previous = front();
  const idle = render("idle");
  expect(previous.dataset.clip).toBe("rest");
  await start(idle);
  expect(host.querySelectorAll("canvas")).toHaveLength(1);
  expect(front()).toBe(previous);
  expect(front().dataset.clip).toBe("idle");
});

it("尺寸和屏幕倍率变化沿用播放进度，稳定帧不测布局或重置画布", async () => {
  side = 158;
  const video = render();
  await start(video);
  const canvas = front();
  expect(canvas.width).toBe(316);
  const setWidth = vi.spyOn(canvas, "width", "set");
  measure.mockClear();
  act(nextFrame);
  expect(measure).not.toHaveBeenCalled();
  expect(setWidth).not.toHaveBeenCalled();
  side = 226;
  act(() => resize([{ contentRect: measure() } as ResizeObserverEntry], {} as ResizeObserver));
  act(nextFrame);
  expect(canvas.width).toBe(452);
  for (const dpr of [3, 2]) {
    vi.stubGlobal("devicePixelRatio", dpr);
    act(() => { resolution.dispatchEvent(new Event("change")); });
    act(nextFrame);
    expect(canvas.width).toBe(dpr === 3 ? 512 : 452);
  }
  expect(front()).toBe(canvas);
  expect(host.querySelector("video")).toBe(video);
  expect(video.play).toHaveBeenCalledTimes(1);
  expect(video.pause).not.toHaveBeenCalled();
});

it("缺少尺寸监听时随窗口更新，已播完的预览只在分辨率变化时补画末帧", async () => {
  vi.stubGlobal("ResizeObserver", undefined);
  vi.stubGlobal("matchMedia", undefined);
  side = 0;
  const video = render();
  video.loop = false;
  await start(video);
  expect(front().width).toBe(320);
  Object.defineProperty(video, "ended", { value: true });
  act(() => { video.dispatchEvent(new Event("ended")); });
  drawImage.mockClear();
  side = 150;
  act(() => {
    window.dispatchEvent(new Event("resize"));
    window.dispatchEvent(new Event("resize"));
  });
  expect(drawImage).toHaveBeenCalledExactlyOnceWith(video, 0, 0, 300, 600);
  expect([front().width, front().height]).toEqual([300, 300]);
  expect(video.play).toHaveBeenCalledOnce();
});

it("换动作时保留旧画布直到新帧就绪，解码失败回退静态图", async () => {
  await start(render());
  const previous = front();
  const staleFrame = nextFrame;
  side = 128;
  const video = render("wave");
  expect(front()).toBe(previous);
  expect(previous.width).toBe(452);
  await start(video);
  act(staleFrame);
  expect(front()).toBe(previous);
  expect(front().dataset.clip).toBe("wave");
  expect(front().width).toBe(256);
  act(() => { video.dispatchEvent(new Event("error")); });
  expect(front()).toBeNull();
  expect(host.querySelector("img")).toBeTruthy();
  expect(video.pause).toHaveBeenCalledOnce();
});

it("隐藏时释放帧回调和尺寸监听，只保留静态图", async () => {
  const video = render();
  await start(video);
  render("idle", true);
  expect(host.querySelector("video, canvas")).toBeNull();
  expect(host.querySelector("img")).toBeTruthy();
  expect(cancelFrame).toHaveBeenCalledWith(7);
  expect(disconnect).toHaveBeenCalledOnce();
  expect(video.pause).toHaveBeenCalledOnce();
  drawImage.mockClear();
  measure.mockClear();
  resolution.dispatchEvent(new Event("change"));
  act(nextFrame);
  expect(measure).not.toHaveBeenCalled();
  expect(drawImage).not.toHaveBeenCalled();
});
