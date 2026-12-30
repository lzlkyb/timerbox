import { useState } from "react";
import { ArrowUpRight, ChevronLeft, ChevronRight, ExternalLink, RefreshCw } from "lucide-react";
import type { CloudAdminOverview } from "../../api";
import { workerLabel } from "../../api/labels";
import { fmtDateTime, tierName, yuan } from "./membershipModel";

interface Props {
  overview: CloudAdminOverview;
  loading: boolean;
  refresh: () => void;
  openReport: (filters: Record<string, string>) => void;
  open: (target: "users" | "orders" | "membership" | "platform" | "audit", filter?: string) => void;
}

const percent = (value: number | null) => value == null ? "—" : value + "%";
const seconds = (value: number | null) => value == null ? "未采集" : value + " 秒";

export default function AdminOverview({ overview, loading, refresh, open, openReport }: Props) {
  const { stats, trends = [], workers, business, launch_gift: gift, sites } = overview;
  const installs = stats?.installs;
  const [range, setRange] = useState(7);
  const [date, setDate] = useState("");
  const points = installs?.days.slice(-range) ?? [];
  const focus = points.find(p => p.day === date) ?? points[points.length - 1];
  const capacity = business?.capacity;
  const renewal = business?.renewal;
  const conversion = business?.conversion;
  const days = business?.window_days ?? 30;
  const [selected, select] = useState("");
  const [offset, setOffset] = useState(0);
  const end = trends.length > offset ? trends.length - offset : trends.length;
  const visible = trends.slice(Math.max(0, end - 7), end);
  const day = visible.find(d => d.day === selected) ?? visible[visible.length - 1];
  const peak = Math.max(1, ...trends.map(d => d.runs));
  const limited = sites.filter(s => s.status === "paused" || s.used_today >= s.daily_cap);
  const successRate = stats?.runs_7d ? (100 * stats.successful_runs_7d / stats.runs_7d).toFixed(1) + "%" : "—";

  return (
    <section className="admin-summary" id="cloud-admin-overview" role="tabpanel" aria-label="云端运营概览">
      <header>
        <h2>服务运行情况</h2>
        <button className="btn btn-ghost btn-sm" type="button" onClick={refresh} disabled={loading}>
          <RefreshCw size={14} />{loading ? "刷新中…" : "刷新数据"}
        </button>
      </header>
      <div className="admin-metrics">
        <button onClick={() => open("users")}><span>注册用户 <ArrowUpRight /></span><b>{stats?.tenants ?? overview.tenants.length}</b>
          <small>{stats ? "正常 " + stats.active_tenants + " · 近 7 天新增 " + stats.new_tenants_7d : "查看用户列表"}</small></button>
        {stats && <div><span>今日执行</span><b>{stats.runs_today}</b><small>7 天 {stats.runs_7d} 次 · 成功 {successRate}</small></div>}
        {business && <>
          <button onClick={() => open("membership")}><span>有效付费会员 <ArrowUpRight /></span><b>{business.active_paid}</b><small>近 {days} 天付费 {business.new_paid_30d} 人</small></button>
          <button onClick={() => open("orders")}><span>近 {days} 天实收 <ArrowUpRight /></span><b>{yuan(business.paid_30d_cents)}</b><small>退款 {business.refunds_30d} 笔 · {yuan(business.refunds_30d_cents)}</small></button>
        </>}
      </div>
      {installs && <details className="panel install-stats">
        <summary><b>桌面活跃安装</b>{!installs.enabled && <span>已停收</span>}
          {installs.active ? <><span>今日 <b>{installs.active}</b></span><span>仅未登录 <b>{installs.guest}</b></span>
            <span>自动执行 <b>{installs.automatic}</b></span><span>曾登录 <b>{installs.ratio}</b></span></> : <span>今日暂无数据</span>}
        </summary>
        <header>
          <span>本周 {installs.week || "—"} · 本月 {installs.month || "—"} · 今日登录状态未知 {installs.active ? installs.unknown : "—"}</span>
          <select aria-label="活跃安装趋势范围" value={range} onChange={e => { setRange(Number(e.target.value)); setDate(""); }}>
            <option value="7">近 7 天</option><option value="30">近 30 天</option>
          </select>
        </header>
        <div className="install-series" role="group" aria-label="每日活跃安装">
          {points.map(p => <button key={p.day} type="button" aria-pressed={focus === p} onClick={() => setDate(p.day)}
            title={p.day + " · " + (p.active || "暂无数据")}><i style={{ height: p.height + "%" }} /></button>)}
        </div>
        <div className="admin-infra"><small>{points[0]?.day}</small><output>{focus?.day} · {focus?.active || "暂无数据"}</output><small>{points[points.length - 1]?.day}</small></div>
        {installs.active > 0 && <p>今日系统 · {installs.platforms}<br />今日版本前 8 · {installs.versions}</p>}
        <small>按北京时间自然日、周、月估算安装量。自动执行与登录分类可重叠，曾登录占比仅统计登录状态已知的安装。</small>
      </details>}
      <div className="admin-pair">
        <section className="panel admin-plot">
          <header>
            <h3>每日执行{day && " · " + visible.length + " 天"}</h3>
            <small>北京时间</small>
            {trends.length > 7 && <div className="admin-weeks">
              <button aria-label="前 7 天" disabled={end <= 7} onClick={() => setOffset(offset + 7)}><ChevronLeft /></button>
              <button aria-label="后 7 天" disabled={!offset} onClick={() => setOffset(offset - 7)}><ChevronRight /></button>
            </div>}
          </header>
          {day ? <>
            <div className="admin-bars" role="group" aria-label="每日执行趋势">
              {visible.map(d => <button key={d.day} aria-pressed={d === day} onClick={() => select(d.day)}
                aria-label={d.day + " 共 " + d.runs + " 次，成功 " + d.successful_runs + " 次，失败 " + d.failed_runs + " 次"}>
                <strong>{d.runs}</strong>
                <i style={{ height: (d.runs / peak * 72) + "px" }}>
                  <i style={{ height: d.runs ? (100 * d.failed_runs / d.runs) + "%" : 0 }} />
                  <i style={{ height: d.runs ? (100 * d.successful_runs / d.runs) + "%" : 0 }} />
                </i>
                <time>{d.day.slice(5)}</time>
              </button>)}
            </div>
            <div className="admin-day" aria-live="polite"><b>{day.day.slice(5)}</b><span>成功 {day.successful_runs}</span><span>失败 {day.failed_runs}</span>新增用户 {day.tenants}</div>
            <small>{visible.reduce((n, d) => n + d.successful_runs, 0)} 次成功 / {visible.length} 天 · 共 {visible.reduce((n, d) => n + d.runs, 0)} 次，失败 {visible.reduce((n, d) => n + d.failed_runs, 0)} 次</small>
            <button className="admin-report" onClick={() => openReport({ section: "runs", day: day.day })}>
              当日明细 <ExternalLink />
            </button>
          </> : <p>{!stats && !business ? "当前云端未返回运营统计。可继续查看用户和站点配额。" : "暂无每日趋势数据"}</p>}
        </section>
        <section className="panel admin-queue">
          <h3>需要关注</h3>
          {business && <>
            <button onClick={() => open("orders", "unmatched")}>待认领流水 <b>{business.unmatched_pending} 笔 <ArrowUpRight /></b></button>
            <button onClick={() => open("membership", "expiring")}>7 天内到期 <b>{business.expiring_7d} 人 <ArrowUpRight /></b></button>
          </>}
          <button onClick={() => open("platform", "sites")}>暂停或达限站点 <b>{limited.length} 个 <ArrowUpRight /></b></button>
          {stats && <>
            <button title="网页报表 · 近 90 天到期积压" onClick={() => openReport({ section: "jobs", status: "due", days: "90" })}>
              {stats.due_jobs ? "到期积压 · 最久 " + stats.oldest_due_seconds + " 秒" : "没有到期作业积压"}<b>{stats.due_jobs} 个 <ExternalLink /></b>
            </button>
            <div>7 天需授权或结果不明 <b>{stats.attention_runs_7d} 次</b></div>
            <button title="网页报表 · 近 30 天失败通知" onClick={() => openReport({ section: "notifications", status: "failed", days: "30" })}>
              通知投递失败 <b>{stats.failed_notifications} 条 <ExternalLink /></b>
            </button>
          </>}
        </section>
      </div>
      {stats && <div className="panel admin-infra">
        <span>近 24 小时联系过云端的配对设备 <b>{stats.active_devices_24h} / {stats.devices}</b></span>
        <button title="网页报表 · 北京时间近 7 个自然日" onClick={() => openReport({ section: "runs", status: "failed", days: "7" })}>
          7 天失败 <b>{stats.failed_runs_7d} 次</b> <ExternalLink />
        </button>
        <span>启用的云端任务 <b>{stats.cloud_tasks}</b></span>
        <span>后台循环 <b>{workers?.length ? workers.filter(w => w.up).length + " / " + workers.length : "—"}</b></span>
      </div>}
      {business && <section className="panel admin-business">
        <header><h3>商业概览 · 转化与续费 · 近 {days} 天</h3><small>有效订阅 {business.paid_subs} · 永久会员 {business.legacy}</small></header>
        <div className="admin-rates">
          {conversion && <div><b>免费转付费 {percent(conversion.rate_pct)}</b><small>首次付费 {conversion.paid_users} / 窗口初免费普通账号 {conversion.free_base}</small></div>}
          {renewal && <div><b>到期续费 {percent(renewal.rate_pct)}</b><small>续费 {renewal.renewed_users} / 到期 {renewal.expired_users} · 流失 {renewal.churned_users} 人</small></div>}
        </div>
        <div className="admin-plans">套餐分布{business.plan_counts.map(p => <span key={p.tier}>{tierName(p.tier)} <b>{p.count}</b></span>)}{!business.plan_counts.length && " · 暂无数据"}</div>
        {!!renewal?.trend?.length && <details><summary>每日续费明细</summary>{renewal.trend.map(d => <div key={d.day}>{d.day}　到期 {d.expired}　续费 {d.renewed}　流失 {d.churned}</div>)}</details>}
      </section>}
      {capacity && <section className="panel admin-capacity">
        <h3>调度与容量</h3>
        <p>排队 {capacity.queued_jobs} 个 · 队列逾期 {capacity.due_jobs} 个、最久 {capacity.oldest_due_seconds} 秒</p>
        <p>今日执行 {capacity.runs_today} · 近 7 天执行 {capacity.runs_7d} · 作业完成 {capacity.finished_jobs_7d} · 重试 {capacity.retry_jobs_7d}（{percent(capacity.retry_rate_pct)}）</p>
        <p>作业延迟　平均 {seconds(capacity.job_latency_avg_secs)} · 最长 {seconds(capacity.job_latency_max_secs)}</p>
        <p>套餐使用率 {percent(capacity.plan_utilization_pct)}（{capacity.paid_tenants_with_limit} 个限额付费账号） · 站点饱和度 {capacity.busiest_site} {percent(capacity.site_saturation_pct)}</p>
        <small>存储成本 {capacity.storage_cost} · 执行成本 {capacity.compute_cost}</small>
      </section>}
      {!!workers?.length && <section className="panel cloud-admin-workers"><h3>后台循环</h3>{workers.map(w => <div key={w.name}>
        <span className={w.up ? "cloud-worker-dot is-up" : "cloud-worker-dot"} />
        <strong>{w.label ?? workerLabel(w.name)}</strong><span>{w.up ? "运行中" : "异常或尚未启动"}</span>
        <small>重启 {w.restarts} · 错误 {w.errors} · {w.last_poll_seconds == null ? "暂无轮询记录" : "上次轮询 " + w.last_poll_seconds + " 秒前"}</small>
      </div>)}</section>}
      {!!overview.zepp_egresses?.length && <section className="panel admin-capacity">
        <h3>Zepp 出口</h3>
        {overview.zepp_egresses.map(row => <p key={row.id}>{row.id} · {row.kind} · {row.summary} · 绑定 {row.bound_accounts} 个账号 · {row.cooldown_seconds > 0 ? "冷却剩余 " + row.cooldown_seconds + " 秒" : "正常"}</p>)}
      </section>}
      {gift && <div className="panel">首发赠送 {gift.batch_key} · 已发放 {gift.granted} 人 · 失败 {gift.failed} 人{gift.last_at ? " · 最近 " + fmtDateTime(gift.last_at) : ""}</div>}
    </section>
  );
}
