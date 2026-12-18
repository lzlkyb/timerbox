import { useMemo, useState } from "react";
import type { RunRecord } from "../../api";
import { accountResults } from "../../accountResults";
import { balanceText, creditText, dollarText } from "../../执行明细";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";

export function localDay() {
  const now = new Date();
  return [now.getFullYear(), String(now.getMonth() + 1).padStart(2, "0"), String(now.getDate()).padStart(2, "0")].join("-");
}

const usdTemplates = ["agentrouter.daily-login", "agentrouter-audit-checkin", "agentrouter-claim-checkin"];
const numeric = (value: number) => value.toLocaleString("zh-CN", { maximumFractionDigits: 4 });

interface Props {
  logs: RunRecord[];
  query?: string;
  accountKey?: string;
  onViewLog?: (id: string) => void;
}

/** 资产列表默认只露前 5 个账号：账号一多，卡片堆满整屏反而找不到想看的那一个。 */
const PAGE = 5;

export default function AccountAssets({ logs, query = "", accountKey = "", onViewLog }: Props) {
  const day = localDay();
  const groups = useMemo(() => accountResults(logs, day), [logs, day]);
  const [expanded, setExpanded] = useState(false);
  const term = query.trim().toLowerCase();
  const matching = groups.filter(group => (!accountKey || group.key === accountKey) && (!term || [group.label, ...group.records.map(row => row.task_name)].some(label => label.toLowerCase().includes(term))));
  if (!groups.length || accountKey && !groups.some(group => group.key === accountKey)) return null;
  const collapsible = !expanded && !accountKey && !term && matching.length > PAGE;
  const visible = collapsible ? matching.slice(0, PAGE) : matching;
  return <section className="account-assets" aria-label="账号资产">
    <div className="asset-heading">
      <div><h2>我的账号资产</h2><p>按平台与登录账号分别查看，不跨账号合并余额</p></div>
      <small>来自执行回执</small>
    </div>
    {!matching.length && <p className="muted">没有匹配的账号资产</p>}
    {matching.length > 0 && <div className="asset-list">
      {visible.map(group => {
        const reading = group.records.find(record => {
          const after = record.checkin?.balance?.after;
          return after && Number.isSafeInteger(after.quota) && after.quota >= 0 && after.per_unit > 0;
        });
        const balance = reading?.checkin?.balance?.after;
        const usd = reading?.checkin && usdTemplates.includes(reading.checkin.template_id);
        const creditsReading = group.records.find(record => {
          const credits = record.checkin?.balance?.credits;
          return credits && Number.isFinite(credits.remaining) && credits.remaining >= 0;
        });
        const credits = creditsReading?.checkin?.balance?.credits;
        const rewardSummary = [...group.rewards].map(([unit, value]) => ({ unit, ...value }));
        // 余额和积分已经在上面的指标里展示，详情行里不再重复一遍。
        const latestCheckin = group.latest.checkin!;
        const detail = balanceText(credits && latestCheckin.balance
          ? { ...latestCheckin, balance: { ...latestCheckin.balance, credits: null } }
          : latestCheckin);
        const hasRewards = rewardSummary.length > 0;
        const hasAny = Boolean(balance || credits || hasRewards || detail);
        const readAt = credits?.at || creditsReading?.time || "";
        return <article className="account-asset" key={group.key}>
          <div className="asset-title">
            {siteBrand(latestCheckin.template_id) && <SiteLogo brand={siteBrand(latestCheckin.template_id)!} size="xs" />}
            <h3>{group.label}</h3>
            <span className="secondary-badge muted">{group.historical ? "历史记录" : "独立统计"}</span>
            {onViewLog && <button type="button" className="btn btn-ghost btn-sm asset-link" onClick={() => onViewLog(group.latest.id)}>查看执行明细</button>}
          </div>
          <div className="asset-metrics">
            {balance && <span className="asset-metric">
              <small>余额</small>
              <b>{usd ? dollarText(balance.quota / balance.per_unit) : numeric(balance.quota)}{!usd && <i> 额度</i>}</b>
            </span>}
            {credits && <span className="asset-metric">
              <small>剩余积分</small>
              <b>{creditText(credits.remaining)}<i> 积分</i></b>
            </span>}
            {rewardSummary.map(reward => <span className="asset-metric" key={reward.unit}>
              <small>今日{reward.unit}</small>
              <b>+{reward.today.toLocaleString("zh-CN")}</b>
              <em>7 天 +{reward.week.toLocaleString("zh-CN")}</em>
            </span>)}
            {readAt && <span className="asset-metric asset-metric-muted"><small>读取时间</small><span>{readAt}</span></span>}
          </div>
          {!hasAny && <p className="asset-note">该站点回执未提供余额与奖励</p>}
          {detail && <p className="asset-note">{detail}</p>}
          {group.historical && <p className="asset-note">旧记录缺少账号信息和授权标识，已单独保留。</p>}
        </article>;
      })}
    </div>}
    {matching.length > PAGE && !accountKey && !term && <button type="button" className="btn btn-ghost btn-sm asset-more" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
      {collapsible ? "展开其余 " + (matching.length - PAGE) + " 个账号" : "收起"}
    </button>}
    <p className="asset-note">奖励统计仅覆盖本机保留的执行记录；延迟到账、待核实和已签到回执不重复计奖。余额以站点为准。</p>
  </section>;
}
