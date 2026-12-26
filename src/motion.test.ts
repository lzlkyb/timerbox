import { afterEach, expect, it, vi } from "vitest";
import { animateUI, exitMotion, motionAllowed, observeMotion } from "./motion";

function panel() {
  const element = document.body.appendChild(document.createElement("div"));
  const animations: { cancel: ReturnType<typeof vi.fn>; finish: () => void }[] = [];
  element.animate = vi.fn(() => {
    let finish!: () => void;
    let cancel!: () => void;
    const finished = new Promise<void>((resolve, reject) => { finish = resolve; cancel = reject; });
    const animation = { finished, finish, cancel: vi.fn(cancel) };
    animations.push(animation);
    return animation as unknown as Animation;
  });
  return { element, animations };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
  document.documentElement.removeAttribute("data-panel-paused");
});

it("连续切换只保留最后一次位移动画", async () => {
  const { element, animations } = panel();
  animateUI(element, [{ opacity: .5 }, { opacity: 1 }]);
  animateUI(element, [{ opacity: .9 }, { opacity: 1 }]);
  expect(animations[0].cancel).toHaveBeenCalledOnce();
  await Promise.resolve();
  animations[1].finish();
  expect(animations[1].cancel).not.toHaveBeenCalled();
});

it("重复关闭只执行一次，窗口隐藏时不用等待最后一帧", async () => {
  const { element, animations } = panel();
  const close = vi.fn();
  const stop = observeMotion(false);
  exitMotion(element, close);
  exitMotion(element, close);
  expect(element.inert).toBe(true);
  expect(animations).toHaveLength(1);
  expect(close).not.toHaveBeenCalled();
  document.documentElement.toggleAttribute("data-panel-paused", true);
  document.dispatchEvent(new Event("timerbox:panel-activity"));
  await Promise.resolve();
  expect(close).toHaveBeenCalledOnce();
  expect(motionAllowed()).toBe(false);
  stop();
});

it("应用、系统与页面可见性都能停止动效，清理后不影响下一次挂载", async () => {
  const { element, animations } = panel();
  const media = Object.assign(new EventTarget(), { matches: false });
  vi.stubGlobal("matchMedia", () => media);
  const close = vi.fn();
  const stop = observeMotion(true);
  expect(document.documentElement.dataset.reduceMotion).toBe("true");
  exitMotion(element, close);
  expect(close).toHaveBeenCalledOnce();
  expect(element.animate).not.toHaveBeenCalled();
  stop();
  const cleanup = observeMotion(false);
  animateUI(element, [{ opacity: 1 }]);
  media.matches = true;
  media.dispatchEvent(new Event("change"));
  expect(animations[0].cancel).toHaveBeenCalledOnce();
  expect(document.documentElement.dataset.reduceMotion).toBe("true");
  media.matches = false;
  media.dispatchEvent(new Event("change"));
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  expect(motionAllowed()).toBe(false);
  expect(document.documentElement.hasAttribute("data-motion-hidden")).toBe(true);
  cleanup();
  expect(document.documentElement.dataset.reduceMotion).toBeUndefined();
});
