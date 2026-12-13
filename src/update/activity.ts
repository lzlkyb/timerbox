import type { Busy } from "../api";
import type { RestartSafety } from "../useUpdateRestartSafety";

/**
 * 当前会挡住安装的那件事；没有则 `null`。
 *
 * 两个来源合并成一口径：
 * - `rejected`：用户点过安装、被后端当场拒了。这是最具体的一条（后端在锁底下
 *   当场判定，不是几秒前的轮询快照），优先用它。
 * - `safety`：弹框打开期间的轮询结论。用它的价值是**在点之前**就能看到。
 *
 * `unknown` 不算阻挡，也不算空闲 —— 由 [`safetyUnknown`] 单独表达，
 * 让界面说「读不到状态」而不是替用户做一个它不知道的判断。
 */
export function blockerOf(safety: RestartSafety, rejected: Busy | null): Busy | null {
  if (rejected) return rejected;
  if (safety.state !== "known") return null;
  const { state, task } = safety.activity;
  return state === "idle" ? null : { kind: state, task };
}

/** 读不到任务状态。界面要区别于「空闲」与「有任务」两种确定结论。 */
export function safetyUnknown(safety: RestartSafety): boolean {
  return safety.state === "unknown";
}

/** 还在查。此时不该显示任何结论，避免「有任务」闪一下又消失。 */
export function safetyChecking(safety: RestartSafety): boolean {
  return safety.state === "checking";
}
