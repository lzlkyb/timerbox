import { useMemo } from "react";
import type { RunRecord } from "../../api";
import { accountResults } from "../../accountResults";
import { balanceText } from "../../执行明细";

export function localDay() {
  const now = new Date();
  return [now.getFullYear(), String(now.getMonth() + 1).padStart(2, "0"), String(now.getDate()).padStart(2, "0")].join("-");
}

interface Props {
  logs: RunRecord[];
  query?: string;
  accountKey?: string;
  onViewLog?: (id: string) => void;
}

export default function AccountAssets({ logs, query = "", accountKey = "", onViewLog }: Props) {
  const day = localDay();
  const groups = useMemo(() => accountResults(logs, day), [logs, day]);
  const term = query.trim().toLowerCase();
  const visible = groups.filter(group => (!accountKey || group.key === accountKey) && (!term || [group.label, ...group.records.map(row => row.task_name)].some(label => label.toLowerCase().includes(term))));
  if (!groups.length || accountKey && !groups.some(group => group.key === accountKey)) return null;
  return <section className="account-assets" aria-label="账号资产">
    <div className="asset-heading"><div><h2>我的账号资产</h2><p>按平台与登录账号分别查看，不跨账号合并余额</p></div><small>来自执行回执</small></div>
    <div className="account-asset-grid">
      {!visible.length && <p className="muted">没有匹配的账号资产</p>}
      {visible.map(group => {
        const reading = group.records.find(record => {
          const after = record.checkin?.balance?.after;
          return after && Number.isSafeInteger(after.quota) && after.quota >= 0 && after.per_unit > 0;
        });
        const balance = reading?.checkin?.balance?.after;
        const rewardSummary = [...group.rewards].map(([unit, value]) => ({ unit, ...value }));
        const usd = reading?.checkin && ["agentrouter.daily-login", "agentrouter-audit-checkin", "agentrouter-claim-checkin"].includes(reading.checkin.template_id);
        return <article className="account-asset" key={group.key}>
          <header><h3>{group.label}</h3><span className="secondary-badge muted">{group.historical ? "历史记录" : "账号独立统计"}</span></header>
          <span className="asset-caption">最近读取的余额</span>
          <strong className="asset-balance">{balance ? usd ? "$" + (balance.quota / balance.per_unit).toLocaleString("zh-CN", { maximumFractionDigits: 6 }) : balance.quota.toLocaleString("zh-CN") : "暂未获取"}{balance && !usd && <small> 额度</small>}</strong>
          {reading && <small>读取于 {reading.checkin?.balance?.after_at || reading.time}</small>}
          {rewardSummary.length ? <dl className="asset-rewards">{rewardSummary.map(reward => <div key={reward.unit}><dt>{group.latest.checkin!.site} {reward.unit}</dt><dd>今日已记录 +{reward.today.toLocaleString("zh-CN")}<span>近 7 天已记录 +{reward.week.toLocaleString("zh-CN")}</span></dd></div>)}</dl>
            : <p className="asset-note">暂未获取可统计的奖励数额</p>}
          <p className="asset-note">{balanceText(group.latest.checkin!) || "最近执行未返回余额与奖励"}</p>
          <p className="asset-note">凭证有效期、积分到期时间：站点暂未提供</p>
          {group.historical && <p className="asset-note">旧记录缺少授权标识，按原任务保留，未与新授权合并。</p>}
          {onViewLog && <button type="button" className="btn btn-ghost btn-sm" onClick={() => onViewLog(group.latest.id)}>查看执行明细</button>}
        </article>;
      })}
    </div>
    <p className="asset-note">奖励统计仅覆盖本机保留的执行记录；延迟到账、待核实和已签到回执不重复计奖。余额以站点为准。</p>
  </section>;
}
