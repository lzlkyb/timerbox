import { invoke } from "@tauri-apps/api/core";
import type { Window } from "@tauri-apps/api/window";

/**
 * macOS 窗口动作与状态。
 *
 * mac 上不能直接调 `win.toggleMaximize()`：窗口用的是原生 Overlay 标题栏，
 * 全屏进出是异步的（Space 切换 + 动画），关闭/最小化必须排队等全屏退完。
 * 这套排序在后端 `mac_window` 的状态机里，前端只负责发动作、显示状态。
 */

export type MacWindowMode = "windowed" | "entering" | "fullscreen" | "exiting";

export type MacWindowAction = "minimize" | "toggle-fullscreen" | "toggle-maximize";

export function requestMacWindowAction(action: MacWindowAction): Promise<void> {
  return invoke("mac_main_window_action", { action });
}

export function readMacWindowMode(): Promise<MacWindowMode> {
  return invoke<MacWindowMode>("mac_main_window_mode");
}

/**
 * 是否 macOS 渲染进程。用 UA 而不是后端 `get_status`：窗口按钮在首帧就要决定
 * 形态，等不到 IPC 回来。
 *
 * 只认 `Macintosh`，不要匹配 `Mac OS X`——iOS 的 UA 是
 * `(iPhone; CPU iPhone OS 17_0 like Mac OS X)`，含后者不含前者。
 */
export function isMacRuntime(
  userAgent: string | undefined = typeof navigator === "undefined"
    ? undefined
    : navigator.userAgent,
): boolean {
  return typeof userAgent === "string" && userAgent.includes("Macintosh");
}

/**
 * 订阅后端推来的窗口模式，并在订阅完成后补一次当前值。
 *
 * 补初值的原因：事件只在**变化**时发，组件挂载时窗口可能已经处在全屏
 * （用户先按了 ⌃⌘F 再切回来），只监听事件会一直显示成 `windowed`。
 * 初值请求与事件之间可能竞争，用 `receivedEvent` 挡住迟到的快照。
 */
export function watchMacWindowMode(
  win: Window,
  onMode: (mode: MacWindowMode) => void,
): () => void {
  let disposed = false;
  let receivedEvent = false;

  const unlisten = win.listen<MacWindowMode>("app:mac-window-mode", ({ payload }) => {
    receivedEvent = true;
    if (!disposed) onMode(payload);
  });
  void unlisten
    .then(async () => {
      const mode = await readMacWindowMode();
      if (!disposed && !receivedEvent) onMode(mode);
    })
    .catch(() => {});

  return () => {
    disposed = true;
    void unlisten.then((stop) => stop()).catch(() => {});
  };
}
