import { useCallback, useEffect, useRef, useState } from "react";
import { api, type UpdateActivity } from "./api";

/**
 * 安装前预检的结论。
 *
 * `unknown` 不是「空闲」。读不到状态时如果当成可以更新，用户点了照样会被后端拒，
 * 而界面上明明写着「可以更新」—— 那比什么都不说更糟。
 */
export type RestartSafety =
  | { state: "checking" }
  | { state: "unknown" }
  | { state: "known"; activity: UpdateActivity };

/** 轮询间隔。任务通常以分钟计，5 秒足够让用户在点之前看到最新的忙碌状态。 */
const POLL_MS = 5000;

const KINDS = ["idle", "zepp", "checkin", "bind", "other"] as const;

/**
 * 校验后端回包形状。
 *
 * 老版本后端没有这个命令、或以后字段改名，都会落到「不合法」分支 ——
 * 绝不能因为 `activity` 是 `undefined` 就当成空闲。
 */
function valid(value: unknown): value is UpdateActivity {
  if (!value || typeof value !== "object") return false;
  const a = value as UpdateActivity;
  return typeof a.task === "string" && KINDS.includes(a.state);
}

/**
 * 弹框打开期间轮询「现在有没有任务在跑」。
 *
 * 只判定不占位：后端走 `safety::probe`，拿到执行锁立刻放。这一条必须成立，
 * 否则用户盯着更新弹框的这几分钟里，定时任务一场都跑不了。
 *
 * 为什么轮询而不是事件：任务的开始与结束有好几个入口（调度线程、手动执行、
 * 账号绑定），统一发事件要在每处埋点、还容易漏；5 秒一次的开销可以忽略。
 */
export function useUpdateRestartSafety(active: boolean) {
  const [safety, setSafety] = useState<RestartSafety>({ state: "checking" });
  // 只认最后一次请求的结果：慢响应回来时不能把新结论盖回旧值
  const generation = useRef(0);

  const refresh = useCallback(async (): Promise<RestartSafety> => {
    const request = ++generation.current;
    let result: RestartSafety;
    try {
      const activity = await api.getUpdateActivity();
      result = valid(activity) ? { state: "known", activity } : { state: "unknown" };
    } catch {
      result = { state: "unknown" };
    }
    if (request === generation.current) setSafety(result);
    return result;
  }, []);

  useEffect(() => {
    if (!active) return;
    // 每次打开都从「检查中」开始：关着的这段时间可能已经跑过一轮任务了
    setSafety({ state: "checking" });
    const tick = () => {
      // 窗口不可见时不查：后台挂着弹框不代表用户在看，白耗 IPC
      if (!document.hidden) void refresh();
    };
    tick();
    const timer = window.setInterval(tick, POLL_MS);
    document.addEventListener("visibilitychange", tick);
    return () => {
      // 卸载时作废在途请求，防止它回来把已卸载组件的状态写脏
      generation.current += 1;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [active, refresh]);

  return { safety, refresh };
}
