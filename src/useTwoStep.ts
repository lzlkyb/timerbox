import { useCallback, useEffect, useRef, useState } from "react";

/** 进入待确认之后，这么久之内的第二下不算确认：挡住双击与连点。 */
export const MIN_HOLD_MS = 600;
/** 这么久没点第二下，自动退出待确认，不让「确认删除」一直亮着。 */
export const AUTO_DISARM_MS = 8000;

export type Tap = "arm" | "confirm" | "ignored";

/**
 * 两段式确认：第一次点只是进入待确认，第二次才真做。
 *
 * 「确认」必须是一次新的、有意的点击。进入待确认之后马上跟来的第二下（双击、
 * 连点）不算数 —— 否则两段式确认等于没有：按钮换了个样子，位置没变，
 * 第二下正好落在「确认删除」上。
 */
export function useTwoStep<T>() {
  const [armed, setArmed] = useState<T | null>(null);
  const armedAt = useRef(0);

  useEffect(() => {
    if (armed === null) return;
    const id = window.setTimeout(() => setArmed(null), AUTO_DISARM_MS);
    return () => window.clearTimeout(id);
  }, [armed]);

  /** 对 `key` 点了一下。返回这次点击该怎么算。 */
  const tap = useCallback(
    (key: T): Tap => {
      if (armed !== key) {
        armedAt.current = Date.now();
        setArmed(key);
        return "arm";
      }
      if (Date.now() - armedAt.current < MIN_HOLD_MS) return "ignored";
      setArmed(null);
      return "confirm";
    },
    [armed],
  );

  const dismiss = useCallback(() => setArmed(null), []);

  return [armed, tap, dismiss] as const;
}
