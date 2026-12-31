import { useState } from "react";
import { SearchX } from "lucide-react";
import type { BalanceReading, RunRecord } from "../../api";
import { type AccountUsageItem, summarizeUsage } from "../../accountUsage";
import { balanceText, creditText, dollarText, nativeBalance } from "../../执行明细";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";

export function localDay() {
  const now = new Date();
  return [now.getFullYear(), String(now.getMonth() + 1).padStart(2, "0"), String(now.getDate()).padStart(2, "0")].join("-");
}

const usdTemplates = ["agentrouter.daily-login", "agentrouter-audit-checkin", "agentrouter-claim-checkin"];
const numeric = (value: number) => value.toLocaleString("zh-CN", { maximumFractionDigits: 4 });

export function accountBalance(records: RunRecord[], snapshot?: BalanceReading) {
  // 以读数的采样时间为准。云端补拉顺序与实际执行顺序可能不同。
  function parse(b: BalanceReading | undefined, usd: boolean, time?: string) {
    const credits = b?.credits && Number.isFinite(b.credits.remaining) && b.credits.remaining >= 0 ? b.credits : null;
    const after = b?.after;
    const unit = after && Number.isSafeInteger(after.per_unit) && after.per_unit > 0 ? after.per_unit : null;
    const amount = nativeBalance(b) ?? (after && unit && Number.isSafeInteger(after.quota) && after.quota >= 0
      ? usd ? dollarText(after.quota / unit) : numeric(after.quota) + " 额度" : null);
    const used = usd && unit && b?.used_quota != null && Number.isSafeInteger(b.used_quota) && b.used_quota >= 0
      ? dollarText(b.used_quota / unit) : null;
    const readAt = credits?.at || b?.after_at || time;
    return { amount, credits, used, readAt, magicubes: b?.available_magicubes != null };
  }
  let latest = parse(snapshot, true);
  for (const record of records) {
    if (!record.checkin) continue;
    const row = parse(record.checkin.balance, usdTemplates.includes(record.checkin.template_id), record.time);
    if ((row.amount || row.credits) && (row.readAt ?? "") > (latest.readAt ?? "")) latest = row;
  }
  return latest;
}

interface Props {
  accounts: AccountUsageItem[];
  query?: string;
  accountKey?: string;
  onViewLog?: (id: string) => void;
}

/** 资产列表默认只露前 5 个账号：账号一多，卡片堆满整屏反而找不到想看的那一个。 */
const PAGE = 5;

/**
 * 账号用量与资产：全部账号汇总和单账号筛选共用 accountResults 的账号归属；
 * 缺失的余额和积分收起，也不跨平台相加积分。
 */
export default function AccountAssets({ accounts, query = "", accountKey = "", onViewLog }: Props) {
  const [expanded, setExpanded] = useState(false);
  const term = query.trim().toLowerCase();
  const matching = accounts.filter(group => (!accountKey || group.key === accountKey) && (!term || [group.label, ...group.records.map(row => row.task_name)].some(label => label.toLowerCase().includes(term))));
  if (!accounts.length || accountKey && !accounts.some(group => group.key === accountKey)) return null;
  const summary = summarizeUsage(matching);
  const collapsible = !expanded && !accountKey && !term && matching.length > PAGE;
  const visible = collapsible ? matching.slice(0, PAGE) : matching;
  return <section className="account-assets" aria-label="账号资产">
    <div className="asset-heading">
      <div><h2>我的账号资产</h2><p>按平台与登录账号分别查看，不跨账号合并余额与积分</p></div>
      <small>来自执行回执</small>
    </div>
    {!matching.length && <div className="empty panel account-no-results" role="status">
      <SearchX size={24} aria-hidden="true" />
      <strong>没有匹配的账号资产</strong>
      <span>请更换账号或任务名称，或清除搜索以查看全部历史。</span>
    </div>}
    {matching.length > 0 && <div className="asset-summary" role="status" aria-label="账号用量汇总">
      <span>账号 <b>{summary.accounts}</b> 个</span>
      <span>今日执行合计 <b>{summary.todayRuns}</b> 次</span>
      <span>累计执行合计 <b>{summary.totalRuns}</b> 次</span>
      {summary.rewards.map(reward => <span key={reward.site + "·" + reward.unit}>
        {reward.site} {reward.today !== null && <>今日{reward.unit} <b>{numeric(reward.today)}</b> · </>}
        <em>近 7 天 {numeric(reward.week)} {reward.unit}</em>
      </span>)}
    </div>}
    {matching.length > 0 && <div className="asset-list">
      {visible.map(group => {
        const { amount, credits, readAt, used, magicubes } = accountBalance(group.records);
        const rewardSummary = [...group.rewards].map(([unit, value]) => ({ unit, ...value }));
        // 余额和积分已经在上面的指标里展示，详情行里不再重复一遍。
        // 刷步类记录没有 checkin 回执：相关字段留空，只展示次数、结果与授权状态。
        const latestCheckin = group.latest.checkin;
        const detail = latestCheckin
          ? balanceText((credits || amount) && latestCheckin.balance
            ? { ...latestCheckin, balance: { ...latestCheckin.balance, credits: null, remaining_quota: null, available_magicubes: null } }
            : latestCheckin)
          : "";
        return <article className="account-asset" key={group.key}>
          <div className="asset-title">
            {latestCheckin && siteBrand(latestCheckin.template_id) && <SiteLogo brand={siteBrand(latestCheckin.template_id)!} size="xs" />}
            <h3>{group.label}</h3>
            <span className="secondary-badge muted">{group.historical ? "历史记录" : "独立统计"}</span>
            {onViewLog && <button type="button" className="btn btn-ghost btn-sm asset-link" onClick={() => onViewLog(group.latest.id)}>查看执行明细</button>}
          </div>
          <div className="asset-metrics">
            <span className="asset-metric">
              <small>今日执行</small>
              <b>{group.todayRuns}<i> 次</i></b>
            </span>
            <span className="asset-metric asset-metric-muted">
              <small>累计执行</small>
              <span>{group.totalRuns} 次</span>
            </span>
            {amount && <span className="asset-metric">
              <small>{magicubes ? "可用魔粒" : "余额"}</small>
              <b>{amount}</b>
            </span>}
            {used && <span className="asset-metric"><small>累计使用</small><b>{used}</b></span>}
            {credits && <span className="asset-metric">
              <small>剩余积分</small>
              <b>{creditText(credits.remaining)}<i> 积分</i></b>
            </span>}
            {rewardSummary.map(reward => <span className="asset-metric" key={reward.unit}>
              <small>{reward.today !== null ? "今日" : "近 7 天"}{reward.unit}</small>
              <b>{(reward.today ?? reward.week) > 0 && "+"}{numeric(reward.today ?? reward.week)}</b>
              {reward.today !== null && <em>近 7 天 {numeric(reward.week)} {reward.unit}</em>}
            </span>)}
            {readAt && <span className="asset-metric asset-metric-muted"><small>读取时间</small><span>{readAt}</span></span>}
          </div>
          <p className="asset-usage">
            最近结果：{group.latestStatus}（{group.latest.time}） · 授权状态：{group.authLabel} · 相关任务：{group.tasks.length
              ? group.tasks.map(task => `${task.name} ×${task.runs}`).join("、")
              : "暂无"}
          </p>
          {detail && <p className="asset-note">{detail}</p>}
          {group.historical && <p className="asset-note">这些回执缺少可核对的账号标识，已单独保留。</p>}
        </article>;
      })}
    </div>}
    {matching.length > PAGE && !accountKey && !term && <button type="button" className="btn btn-ghost btn-sm asset-more" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
      {collapsible ? "展开其余 " + (matching.length - PAGE) + " 个账号" : "收起"}
    </button>}
    {matching.length > 0 && <p className="asset-note">奖励统计仅覆盖本机保留的执行记录；延迟到账、待核实和已签到回执不重复计奖。不同平台积分单位不合并。</p>}
  </section>;
}
