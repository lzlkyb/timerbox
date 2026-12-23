import { useEffect, useState } from "react";
import { Copy, Maximize2, Minimize2, Minus, Square, X } from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  isMacRuntime,
  requestMacWindowAction,
  watchMacWindowMode,
  type MacWindowMode,
} from "./macWindow";

/**
 * 自绘标题栏窗口按钮。
 *
 * **关闭必须走 `win.close()`，不能写 `win.hide()`。**
 * 后端在 `CloseRequested` 里决定「隐藏还是销毁」：Windows 上未提交输入时隐藏
 * （保留 WebView 里的表单），干净时销毁并释放 WebView2 的约 90MB；macOS 上
 * 一律隐藏（平台惯例，应用留在 Dock/菜单栏）。走 hide() 会绕过这个判断，
 * 用户刚填一半的密码框就会在没有提示的情况下被留下或被丢掉。
 *
 * **macOS 不走 `toggleMaximize()`**：窗口是原生 Overlay 标题栏，全屏进出是异步
 * 的，关闭/最小化要排队等全屏退完。三个动作都发给后端状态机，前端只显示状态。
 *
 * 纯浏览器里 `getCurrentWindow()` 会同步抛错，所以每个动作都兜一层。
 */
function safeWindow() {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}

interface WindowState {
  /** Windows：是否最大化（决定「最大化 / 还原」图标）。 */
  maximized: boolean;
  /** macOS：原生全屏过渡状态。 */
  mode: MacWindowMode;
}

function useWindowState(): WindowState {
  const [maximized, setMaximized] = useState(false);
  const [mode, setMode] = useState<MacWindowMode>("windowed");

  useEffect(() => {
    const win = safeWindow();
    if (!win) return;

    const mac = isMacRuntime();
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const sync = () => {
      void win
        .isMaximized()
        .then((value) => {
          if (alive) setMaximized(value);
        })
        .catch(() => {});
    };
    sync();

    // 拖动边框时 Resized 每像素触发一次，每次都查一次窗口状态会变成 IPC 洪水；
    // 等尺寸停下来再问（与 cc-bridge 的 TitleBarControls 同一口径）。
    const unlisten = win.onResized(() => {
      clearTimeout(timer);
      timer = setTimeout(sync, 120);
    });
    void unlisten.catch(() => {});

    // mac 的全屏状态只能由后端给：它是异步 Space 切换，前端看不到中间态。
    const stopMode = mac
      ? watchMacWindowMode(win, (next) => {
          if (alive) setMode(next);
        })
      : undefined;

    return () => {
      alive = false;
      clearTimeout(timer);
      void unlisten.then(stop => stop()).catch(() => {});
      stopMode?.();
    };
  }, []);

  return { maximized, mode };
}

export default function WindowControls() {
  const mac = isMacRuntime();
  const { maximized, mode } = useWindowState();

  /** 窗口动作统一兜一层：浏览器预览里没有 Tauri 宿主，按钮不该炸。 */
  const run = (action: (win: NonNullable<ReturnType<typeof safeWindow>>) => Promise<void>) => {
    const win = safeWindow();
    if (!win) return;
    void action(win).catch(() => {});
  };

  /** mac 的动作走 IPC 命令，不直接调 window API。 */
  const macAction = (action: "minimize" | "toggle-fullscreen" | "toggle-maximize") => {
    void requestMacWindowAction(action).catch(() => {});
  };

  const transitioning = mode === "entering" || mode === "exiting";
  const fullscreen = mode === "fullscreen";

  if (mac) {
    // Overlay 的系统按钮由宿主隐藏。三色灯和右侧全屏共用同一份原生窗口过渡状态。
    return <div className="window-controls" data-tauri-drag-region="false">
      <div className="mac-traffic">
        <button className="traffic-close" title="关闭窗口（保留在菜单栏）" aria-label="关闭窗口"
          onClick={() => run(win => win.close())}><X size={10} /></button>
        <button className="traffic-minimize" title="最小化" aria-label="最小化"
          onClick={() => macAction("minimize")}><Minus size={10} /></button>
        <button className="traffic-zoom" disabled={mode !== "windowed"}
          title={maximized ? "还原" : "缩放"} aria-label={maximized ? "还原窗口" : "缩放窗口"}
          onClick={() => macAction("toggle-maximize")}>
          {maximized ? <Minimize2 size={9} /> : <Maximize2 size={9} />}
        </button>
      </div>
      <button className="win-btn" disabled={transitioning}
        title={fullscreen ? "退出全屏 (⌃⌘F)" : "进入全屏 (⌃⌘F)"} aria-label={fullscreen ? "退出全屏" : "进入全屏"}
        onClick={() => macAction("toggle-fullscreen")}>
        {fullscreen ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
      </button>
    </div>;
  }

  return (
    <div className="window-controls" data-tauri-drag-region="false">
      <button className="win-btn" title="最小化" aria-label="最小化" onClick={() => run(win => win.minimize())}>
        <Minus size={14} />
      </button>
      <button className="win-btn" title={maximized ? "还原" : "最大化"} aria-label={maximized ? "还原窗口" : "最大化窗口"}
        onClick={() => run(win => win.toggleMaximize())}>
        {maximized ? <Copy size={12} /> : <Square size={12} />}
      </button>
      <button className="win-btn win-close" title="关闭" aria-label="关闭窗口" onClick={() => run(win => win.close())}>
        <X size={15} />
      </button>
    </div>
  );
}
