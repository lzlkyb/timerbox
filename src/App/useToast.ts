import { useCallback, useEffect, useRef, useState } from "react";

export interface Toast {
  toast: string | null;
  notify: (msg: string) => void;
}

/** toast 的定时器要能被下一条消息取消，否则 3.2 秒内连弹两条时第一条会掐掉第二条 */
export function useToast(): Toast {
  const [toast, setToast] = useState<string | null>(null);
  const timer = useRef<number | null>(null);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      setToast(null);
      timer.current = null;
    }, 3200);
  }, []);

  // 卸载时清掉，别让定时器在组件消失后还去 setState
  useEffect(() => () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
  }, []);

  return { toast, notify };
}
