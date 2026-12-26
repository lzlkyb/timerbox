import { useEffect, useMemo, useRef, useState } from "react";
import type { RunRecord } from "../api";

const preference = "timerbox.planMode";
const limit = 6;

/** 保留最近回执及用户选择的视图，后台刷新只提示新结果。 */
export function usePlanReplay(logs: RunRecord[]) {
  const { events, receipts } = useMemo(() => {
    // 云端回执已经同步进本机日志，不混入其他设备仪表盘里可能同名的任务。
    const receipts = new Map<string, RunRecord>();
    for (const run of logs) {
      if (!run.system_event && !receipts.has(run.id)) receipts.set(run.id, run);
    }
    const sorted = [...receipts.values()].sort((a, b) => b.time.localeCompare(a.time));
    return { events: sorted.slice(0, limit).reverse(), receipts };
  }, [logs]);
  const latest = events[events.length - 1];
  const [reviewing, setReviewing] = useState(() => {
    if (!latest) return false;
    try { return localStorage.getItem(preference) !== "plan"; } catch { return true; }
  });
  function choose(replay: boolean) {
    setReviewing(replay);
    try { localStorage.setItem(preference, replay ? "replay" : "plan"); } catch { /* 仅本次有效 */ }
  }

  // 首次加载、补拉旧记录和同一条回执的状态核对都不应提示新结果。
  const previous = useRef(events);
  const [newId, setNewId] = useState<string>();
  useEffect(() => {
    const before = previous.current;
    previous.current = events;
    const prior = before[before.length - 1];
    if (!latest) {
      if (prior) setReviewing(false);
      setNewId(undefined);
    } else if (!before.some(run => run.id === latest.id) && (!prior || latest.time >= prior.time)) {
      setNewId(latest.id);
    }
  }, [events, latest]);

  const [focusId, setFocusId] = useState<string>();
  function openLatest() {
    // 主动定位才重新开始回放，常规刷新保留当前账号及播放进度。
    setFocusId(latest?.id);
    setReviewing(true);
    setNewId(undefined);
  }
  return { events, receipts, more: receipts.size > limit, reviewing, choose, focusId, openLatest,
    notice: newId === latest?.id ? latest : undefined, markSeen: () => setNewId(undefined) };
}
