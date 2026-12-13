import { useEffect, useState } from "react";
import { Copy, Minus, Square, X } from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";

/**
 * 自绘标题栏右侧的窗口按钮。
 *
 * **关闭必须走 `win.close()`，不能写 `win.hide()`。**
 * 后端在 `CloseRequested` 里判断前端有没有未提交输入：有就隐藏（保留 WebView 里的
 * 表单），没有才真正销毁窗口、释放 WebView2 的约 90MB。走 hide() 会绕过这个判断，
 * 用户刚填一半的密码框就会在没有提示的情况下被留下或被丢掉。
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

/** 最大化状态：按钮图标要在「最大化 / 还原」之间切。 */
function useMaximized(): boolean {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const win = safeWindow();
    if (!win) return;

    let alive = true;
    const sync = () => {
      void win
        .isMaximized()
        .then((value) => {
          if (alive) setMaximized(value);
        })
        .catch(() => {});
    };
    sync();

    // 拖动边缘、双击标题栏、系统快捷键（Win+↑）都会改最大化状态，统一听 resize
    const unlisten = win.onResized(sync);
    void unlisten.catch(() => {});

    return () => {
      alive = false;
    };
  }, []);

  return maximized;
}

export default function WindowControls() {
  const maximized = useMaximized();

  const run = (action: (win: NonNullable<ReturnType<typeof safeWindow>>) => Promise<void>) => {
    const win = safeWindow();
    if (!win) return;
    void action(win).catch(() => {});
  };

  return (
    <div className="window-controls">
      <button
        type="button"
        className="win-btn"
        title="最小化"
        aria-label="最小化"
        onClick={() => run((win) => win.minimize())}
      >
        <Minus size={14} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="win-btn"
        title={maximized ? "还原" : "最大化"}
        aria-label={maximized ? "还原窗口" : "最大化窗口"}
        onClick={() => run((win) => win.toggleMaximize())}
      >
        {maximized ? <Copy size={12} aria-hidden="true" /> : <Square size={12} aria-hidden="true" />}
      </button>
      <button
        type="button"
        className="win-btn win-close"
        title="关闭"
        aria-label="关闭窗口"
        onClick={() => run((win) => win.close())}
      >
        <X size={15} aria-hidden="true" />
      </button>
    </div>
  );
}
