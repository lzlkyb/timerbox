import { busyWarning, type Busy } from "../api";
import type { RestartSafety } from "../useUpdateRestartSafety";
import { blockerOf, safetyChecking, safetyUnknown } from "./activity";

interface Props {
  /** 弹框打开期间的轮询结论 */
  safety: RestartSafety;
  /** 已经点过安装、被后端当场拒了的那件事 */
  rejected?: Busy | null;
}

/**
 * 安装前的活动提示。
 *
 * 与「点了被拒之后才弹警告」的区别就在这里：弹框一打开就写清现在在跑什么、
 * 更新会付出什么代价。用户不必先失败一次才知道。
 *
 * 三档各自占位不同：
 * - 查得到且忙 → 说清是哪件事、后果是什么
 * - 查不到   → 说「读不到」，请用户自己确认（不能替他判断成空闲）
 * - 正在查   → 什么都不说，避免结论闪一下又变
 */
export default function ActivityHint({ safety, rejected = null }: Props) {
  if (safetyChecking(safety)) return null;

  const blocker = blockerOf(safety, rejected);
  if (!blocker) {
    if (!safetyUnknown(safety)) return null;
    return (
      <p className="update-activity is-unknown">
        暂时读不到任务状态。安装前请确认没有任务正在执行。
      </p>
    );
  }

  const warn = busyWarning(blocker);
  return (
    <div className="update-activity" role="status">
      <strong>{warn.title}</strong>
      <p>{warn.consequence}</p>
    </div>
  );
}

/** 主按钮该不该换成「仍要更新」：与提示同源，不会出现「写着有任务、按钮却说立即更新」。 */
export function needsForce(safety: RestartSafety, rejected: Busy | null): boolean {
  return blockerOf(safety, rejected) !== null;
}
