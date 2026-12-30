import { afterEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { monitorPanel, whileVisible } from "./panelActivity";

const events = vi.hoisted(() => new Map<string, (event: { payload: boolean }) => void>());
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: (event: { payload: boolean }) => void) => events.set(name, fn),
}));

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("页面隐藏时停止轮询，恢复时只立即刷新一次，卸载后不再恢复", () => {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  const refresh = vi.fn();
  const stop = whileVisible(refresh, 100, true);
  vi.advanceTimersByTime(300);
  expect(refresh).not.toHaveBeenCalled();
  const show = () => document.dispatchEvent(new Event("visibilitychange"));
  hidden.mockReturnValue(false);
  show();
  show();
  expect(refresh).toHaveBeenCalledTimes(1);
  vi.advanceTimersByTime(200);
  expect(refresh).toHaveBeenCalledTimes(3);
  stop();
  show();
  vi.advanceTimersByTime(300);
  expect(refresh).toHaveBeenCalledTimes(3);
});

it("原生隐藏优先于旧心跳回包，重新显示时恢复刷新和动画", async () => {
  vi.useFakeTimers();
  document.body.innerHTML = '<div id="root"><main></main></div>';
  vi.spyOn(window, "requestAnimationFrame").mockReturnValue(1);
  vi.mocked(invoke).mockResolvedValue(true);
  const refresh = vi.fn();
  monitorPanel();
  const stop = whileVisible(refresh, 100);
  const visibility = events.get("app:panel-visible")!;
  events.get("app:panel-probe")!({ payload: true });
  expect(invoke).toHaveBeenCalledWith("ui_heartbeat");
  window.dispatchEvent(new Event("pointerdown"));
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  expect(invoke).not.toHaveBeenCalledWith("panel_action");
  visibility({ payload: false });
  await Promise.resolve();
  expect(document.documentElement.hasAttribute("data-panel-paused")).toBe(true);
  vi.advanceTimersByTime(300);
  expect(refresh).not.toHaveBeenCalled();
  visibility({ payload: true });
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(document.documentElement.hasAttribute("data-panel-paused")).toBe(false);
  stop();
  document.body.replaceChildren();
});
