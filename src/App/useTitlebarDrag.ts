import { useCallback, useEffect, useRef } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { INTERACTIVE_SELECTOR, shouldStartDrag } from "./titlebar";
import { isMacRuntime, requestMacWindowAction } from "./macWindow";

/**
 * 顶栏接管窗口拖拽与双击最大化。
 *
 * 用法：顶栏根元素加 `data-tauri-drag-region="false"` 关掉内置脚本，
 * 再把这里返回的 handler 挂到 `onMouseDown`。只「不调用」内置行为不够——
 * 它走 document 上的冒泡监听，照样会 invoke。
 *
 * 纯浏览器（非 Tauri WebView）里 `getCurrentWindow()` 会同步抛错，
 * 所以每次调用都要兜住：开发时用 `vite` 直接开页面不该白屏。
 */
export function useTitlebarDrag() {
  // 挂载时窗口通常就在前台；focusedAt=0 表示「没记录过」，按已聚焦处理
  const focused = useRef(true);
  const focusedAt = useRef(0);

  useEffect(() => {
    const onFocus = () => {
      focused.current = true;
      focusedAt.current = performance.now();
    };
    const onBlur = () => {
      focused.current = false;
    };
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  return useCallback((event: ReactMouseEvent<HTMLElement>) => {
    if (event.button !== 0) return;

    const target = event.target as HTMLElement | null;
    if (target?.closest(INTERACTIVE_SELECTOR)) return;

    const now = performance.now();
    if (!shouldStartDrag(now, focusedAt.current, focused.current)) {
      // 这一下只负责把窗口拉到前台。消费掉继续时间：紧接着的第二下
      // （手快的双击）要能正常拖动 / 最大化，不能一直被挡。
      focused.current = true;
      focusedAt.current = 0;
      return;
    }

    // 拖拽时不要选中顶栏文字
    event.preventDefault();

    try {
      const win = getCurrentWindow();
      if (event.detail === 2) {
        // mac 的窗口是原生 Overlay 标题栏，最大化交给后端状态机：全屏/最大化
        // 过渡期间它要能拦住后续的关闭与最小化。
        void (isMacRuntime()
          ? requestMacWindowAction("toggle-maximize")
          : win.toggleMaximize()
        ).catch(() => {});
      } else {
        void win.startDragging().catch(() => {});
      }
    } catch {
      // 非 Tauri 环境（浏览器里跑 vite）：拖不了窗口，但不该报错
    }
  }, []);
}
