import { useEffect, useState } from "react";
import { whileVisible } from "./panelActivity";

/**
 * 每隔 `intervalMs` 刷新一次当前时间。
 *
 * 只给真正需要按分钟走时的组件（如时间表上的「当前」指针）用：把节拍放在
 * 组件自己身上，整棵应用树不必跟着每 30 秒重渲一遍。
 */
export function useNow(intervalMs = 30_000): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    return whileVisible(() => setNow(new Date()), intervalMs);
  }, [intervalMs]);
  return now;
}

export function dayAt(now: Date, timezone?: string): string {
  if (timezone) {
    try {
      return now.toLocaleDateString("sv-SE", { timeZone: timezone });
    } catch {
      // 旧服务返回的时区不受当前系统支持时，沿用本机日期。
    }
  }
  return [now.getFullYear(), now.getMonth() + 1, now.getDate()]
    .map((n) => String(n).padStart(2, "0"))
    .join("-");
}

/**
 * 本地日期 `YYYY-MM-DD`，跨过午夜才更新。
 *
 * 任务卡只需要「今天是哪天」，不需要跟着分钟重渲；轮询每 30 秒看一眼，
 * 没跨日就返回同一个值，React 会跳过重渲。
 */
export function useLocalDay(timezone?: string): string {
  const [day, setDay] = useState(() => dayAt(new Date(), timezone));
  useEffect(() => {
    return whileVisible(() => {
      const next = dayAt(new Date(), timezone);
      setDay((prev) => (prev === next ? prev : next));
    }, 30_000);
  }, [timezone]);
  return day;
}
