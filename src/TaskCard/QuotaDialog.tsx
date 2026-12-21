import { CircleAlert } from "lucide-react";
import type { CloudQuotaError, TaskConfig } from "../api";
import BaseDialog from "../BaseDialog";

interface Props {
  task: TaskConfig;
  quota: CloudQuotaError;
  onClose: () => void;
  /** 「管理名额」：跳到云端中心 */
  onManage: () => void;
  /** 「升级会员」：就地弹出会员升级弹框；未提供时退回「管理名额」的去向 */
  onUpgrade?: () => void;
}

const TIER_LABEL: Record<string, string> = {
  free: "Free（免费版）",
  starter: "Starter（轻享版）",
  plus: "Plus（个人版）",
  pro: "Pro（畅享版）",
  max: "Max（专业版）",
  legacy_pro: "Legacy Pro（历史 Pro）",
  legacy_invite: "Legacy Invite（历史邀请档）",
};

/**
 * 把任务切到云端时套餐名额不够（方案 §9.2）：展示当前占用，给出
 * 「管理名额」「升级会员」「继续本地执行」三个选择；任务仍留在本机继续执行，不丢配置。
 */
export default function QuotaDialog({ task, quota, onClose, onManage, onUpgrade }: Props) {
  const isAccount = quota.code === "cloud_account_limit_reached";
  const what = isAccount ? "云端账号" : "云端任务";
  const required = TIER_LABEL[quota.required_tier] ?? quota.required_tier;
  const used = quota.limit > 0 ? Math.min(quota.used, quota.limit) : quota.used;
  const pct = quota.limit > 0 ? Math.min(100, Math.round((quota.used / quota.limit) * 100)) : 100;
  return (
    <BaseDialog aria-label="云端名额已满" onDismiss={onClose}>
      <div className="panel cloud-login-card quota-dialog">
        <div className="cloud-login-mark">
          <CircleAlert size={21} aria-hidden="true" />
        </div>
        <h2>{what}名额已满</h2>
        <p>
          「{task.name}」暂时不能改由云端执行：当前套餐的{what}上限为 {quota.limit} 个，你已占用 {quota.used} 个。
          {quota.error ? ` ${quota.error}。` : ""}
        </p>
        <div className="quota-usage" role="group" aria-label={`${what}占用`}>
          <div className="quota-bar" role="progressbar" aria-valuenow={used} aria-valuemax={quota.limit} aria-label={`${what}占用`}>
            <i style={{ width: `${pct}%` }} />
          </div>
          <span>
            当前占用 <strong>{quota.used}</strong> / {quota.limit}
          </span>
        </div>
        <p className="hint">
          {isAccount
            ? "可删除不用的云端账号释放名额，或升级到更高套餐。"
            : "可把不用的云端任务切回本地或删除释放名额，或升级到更高套餐。"}
          {required ? ` 升级到 ${required} 或更高即可继续托管更多。` : ""}
          任务「{task.name}」仍保留在本机，继续按原计划在本地执行。
        </p>
        <div className="cloud-access-actions">
          <button className="btn btn-ghost" type="button" onClick={onClose}>
            继续本地执行
          </button>
          <button className="btn btn-ghost" type="button" onClick={onManage}>
            管理名额
          </button>
          <button className="btn btn-primary" type="button" onClick={onUpgrade ?? onManage}>
            升级会员
          </button>
        </div>
      </div>
    </BaseDialog>
  );
}
