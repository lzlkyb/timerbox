import { useLayoutEffect, useRef } from "react";

interface Props extends Omit<React.DialogHTMLAttributes<HTMLDialogElement>, "onCancel"> {
  /** 按下 Escape / 点遮罩：`blocked` 为真时忽略 */
  onDismiss?: () => void;
  blocked?: boolean;
}

/**
 * 原生 `<dialog>` 的共用外壳：挂载即 `showModal()`，Escape 与点遮罩走同一套关闭逻辑。
 * 浏览器自带焦点圈定与顶层渲染；新建任务、更新弹窗等自定义遮罩继续共用 `useModalFocus`。
 */
export default function BaseDialog({
  className = "location-dialog",
  onDismiss,
  blocked = false,
  children,
  onClick,
  ...rest
}: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const element = dialog.current!;
    if (!element.open) element.showModal();
    return () => element.close();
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
