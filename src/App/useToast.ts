import { useCallback, useEffect, useRef, useState } from "react";

export type ToastTone = "info" | "error";

/** 各页面共用的提示通道：第二条参数 `"error"` 让失败提示用 alert 语义与更长的停留时间 */
export type Notify = (msg: string, tone?: ToastTone) => void;

export interface ToastMessage {
  text: string;
  tone: ToastTone;
}

export interface Toast {
  toast: ToastMessage | null;
  notify: Notify;
}

/** 成功/一般提示停留时间 */
const INFO_MS = 3200;
/** 错误经常带原因，给够读完的时间 */
const ERROR_MS = 6000;

/** toast 的定时器要能被下一条消息取消，否则 3.2 秒内连弹两条时第一条会掐掉第二条 */
export function useToast(): Toast {
  const [toast, setToast] = useState<ToastMessage | null>(null);
  const timer = useRef<number | null>(null);

  const notify = useCallback<Notify>((msg, tone = "info") => {
    setToast({ text: msg, tone });
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      setToast(null);
      timer.current = null;
    }, tone === "error" ? ERROR_MS : INFO_MS);
  }, []);

  // 卸载时清掉，别让定时器在组件消失后还去 setState
  useEffect(() => () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
  }, []);

  return { toast, notify };
}
