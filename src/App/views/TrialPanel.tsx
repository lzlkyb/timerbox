import { Cloud, Monitor } from "lucide-react";
import type { CloudTrial, MembershipAchievements } from "../../api";
import "./trial.css";

export function trialLabel(trial?: CloudTrial | null) {
  if (!trial || trial.state === "paid") return "";
  if (trial.state === "eligible") return `首次托管可体验 ${trial.days} 天`;
  if (trial.state === "full") return "今日体验名额已满";
  if (trial.state === "unavailable") return "新体验暂未开放";
  const days = Math.ceil(((trial.ends_at ?? 0) - Date.now() / 1000) / 86400);
  if (trial.state === "expired" || days <= 0) return "云端托管已暂停";
  return `${trial.state === "transition" ? "过渡期" : "体验"}剩余 ${days} 天`;
}

export function trialBlocked(trial?: CloudTrial | null) {
  return trial?.state === "expired" || trial?.state === "unavailable" || trial?.state === "full"
    || (!!trial?.ends_at && trial.ends_at * 1000 <= Date.now() && trial.state !== "paid");
}

interface Props {
  trial: CloudTrial;
  stats?: MembershipAchievements | null;
  localCount: number;
  returning: boolean;
  create?: () => void;
  upgrade: () => void;
  restore: () => void;
}

export default function TrialPanel({ trial, stats, localCount, returning, create, upgrade, restore }: Props) {
  const blocked = trialBlocked(trial);
  const eligible = trial.state === "eligible";
  const soon = trial.ends_at && trial.ends_at * 1000 - Date.now() <= 3 * 86400000;
  return <div className="panel trial-strip" data-urgent={!!soon || blocked}>
    <Cloud size={20} aria-hidden="true" />
    <div>
      <strong>{trialLabel(trial)}</strong>
      {blocked ? <p>{trial.state === "full" ? "可明天再试，或继续在本地免费执行。" :
        trial.state === "unavailable" ? "本地功能永久免费。开通会员即可使用云端托管。" :
        "本地功能永久免费。开通会员可继续托管，也可以将本机的任务切回本地。"}</p>
        : <>
          <p>{eligible ? "首次成功交接才开始计时，关机也能运行。" : "截止 " + new Date(trial.ends_at! * 1000).toLocaleString() + "。"}到期暂停，不自动扣款。</p>
          <small>{trial.tasks} 项任务 · {trial.accounts} 个账号 · 每天执行 {trial.runs} 次 · AI 每天 {trial.ai} 次 · 1 台设备</small>
        </>}
      {stats && stats.total_success > 0 && <p>今日成功 {stats.today_done} 次 · 累计成功 {stats.total_success} 次 · 连续运行 {stats.streak_days} 天</p>}
    </div>
    <div className="trial-actions">
      {!blocked && create && <button className="btn btn-sm btn-primary" onClick={create}>新建云端任务</button>}
      <button className={blocked ? "btn btn-sm btn-primary" : "btn btn-sm btn-ghost"} onClick={upgrade}>{blocked ? "开通会员" : "查看套餐"}</button>
      {localCount > 0 && <button className="btn btn-ghost btn-sm" disabled={returning} onClick={restore}><Monitor size={14} />{returning ? "正在切换…" : "全部切回本地"}</button>}
    </div>
  </div>;
}
