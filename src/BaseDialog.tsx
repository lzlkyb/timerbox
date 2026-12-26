import { useLayoutEffect, useRef } from "react";
import { exitMotion } from "./motion";

// 仅用于确定会卸载的关闭动作。含未保存草稿、返回上一步的弹窗先自行判断。
export function useDialogExit(close: () => void) {
  const content = useRef<HTMLDivElement>(null);
  const dismiss = () => exitMotion(content.current?.closest("dialog") ?? null, close);
  return { content, dismiss };
}

interface Props extends Omit<React.DialogHTMLAttributes<HTMLDialogElement>, "onCancel"> {
  /** 按下 Escape / 点遮罩：`blocked` 为真时忽略 */
  onDismiss?: () => void;
  blocked?: boolean;
  /** 确认框可优先聚焦安全操作，避免回车直接触发破坏性操作。 */
  initialFocus?: string;
}

/**
 * 原生 `<dialog>` 的共用外壳：挂载即 `showModal()`，Escape 与点遮罩走同一套关闭逻辑。
 * 浏览器自带焦点圈定与顶层渲染；新建任务、更新弹窗等自定义遮罩继续共用 `useModalFocus`。
 */
export default function BaseDialog({
  className = "location-dialog",
  onDismiss,
  blocked = false,
  initialFocus,
  children,
  onClick,
  ...rest
}: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const element = dialog.current!;
    const previous = document.activeElement;
    if (!element.open) element.showModal();
    if (initialFocus) element.querySelector<HTMLElement>(initialFocus)?.focus();
    return () => {
      element.close();
      // 原生回焦未生效时补足，避免抢走另一层弹窗已接管的焦点。
      if (previous instanceof HTMLElement && previous.isConnected &&
          (document.activeElement === document.body || element.contains(document.activeElement))) {
        previous.focus({ preventScroll: true });
      }
    };
  }, []);

  return (
    <dialog
      ref={dialog}
      className={className}
      onCancel={(event) => {
        event.preventDefault();
        if (!blocked) onDismiss?.();
      }}
      onClick={(event) => {
        onClick?.(event);
        if (!event.defaultPrevented && event.target === event.currentTarget && !blocked) {
          onDismiss?.();
        }
      }}
      {...rest}
    >
      {children}
    </dialog>
  );
}
