import { useCallback, useEffect, useRef, useState } from "react";
import { Activity, Check, CloudOff, Copy, Crown, Gauge, ReceiptText, RefreshCw, ServerCog, Ticket, Users } from "lucide-react";
import { api, type CloudAdminInvite, type CloudAdminOverview, type CloudAdminTenant } from "../../api";
import { actionLabel, auditDetailLabel, sourceLabel, workerLabel } from "../../api/labels";
import ConfirmDialog from "../../ConfirmDialog";
import MembershipAdmin from "./MembershipAdmin";
import { fmtDateTime, tierName, yuan } from "./membershipModel";

const REGISTRATION_LABELS: Record<string, string> = {
  invite: "邀请制",
  open: "开放注册",
  closed: "关闭注册",
};

function time(ts: number) {
  return new Date(ts * 1000).toLocaleString();
}

function registrationLabel(mode: string) {
  return REGISTRATION_LABELS[mode] ?? mode;
}

interface Notice {
  kind: "success" | "error";
  text: string;
}

type AdminSection = "overview" | "users" | "membership" | "orders" | "codes" | "referrals" | "incidents" | "platform" | "audit";
const ADMIN_SECTIONS: { id: AdminSection; label: string; icon: typeof Users }[] = [
  { id: "overview", label: "运营概览", icon: Gauge },
  { id: "users", label: "用户与邀请", icon: Users },
  { id: "membership", label: "会员管理", icon: Crown },
  { id: "orders", label: "订单与对账", icon: ReceiptText },
  { id: "codes", label: "兑换码与赠送", icon: Ticket },
  { id: "referrals", label: "推荐运营", icon: Users },
  { id: "incidents", label: "补偿管理", icon: CloudOff },
  { id: "platform", label: "平台设置", icon: ServerCog },
  { id: "audit", label: "安全审计", icon: Activity },
];

/** 云端管理员分区：租户与邀请、注册方式、站点配额、密钥轮换、最近审计。 */
export default function CloudAdminView({ onSessionExpired }: { onSessionExpired?: () => void }) {
  const [overview, setOverview] = useState<CloudAdminOverview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState("");
  const [notice, setNotice] = useState<Notice | null>(null);
  const [invite, setInvite] = useState<CloudAdminInvite | null>(null);
  const [copied, setCopied] = useState(false);
  const [confirmBan, setConfirmBan] = useState<CloudAdminTenant | null>(null);
  const [confirmRotate, setConfirmRotate] = useState(false);
  const [confirmReset, setConfirmReset] = useState<CloudAdminTenant | null>(null);
  const [tempPassword, setTempPassword] = useState<{ email: string; password: string } | null>(null);
  const [copiedPassword, setCopiedPassword] = useState(false);
  const [oldPassword, setOldPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [registration, setRegistration] = useState("invite");
  const [site, setSite] = useState("");
  const [dailyCap, setDailyCap] = useState("200");
  const [siteStatus, setSiteStatus] = useState("open");
  const [section, setSection] = useState<AdminSection>("overview");
  const [tenantQuery, setTenantQuery] = useState("");
  const seq = useRef(0);
  const visibleTenants = (overview?.tenants ?? []).filter((tenant) =>
    (tenant.email + " " + tenant.id + " " + (tenant.is_admin ? "管理员" : "用户") + " " + (tenant.source_label ?? (tenant.source ? sourceLabel(tenant.source) : ""))).toLocaleLowerCase().includes(tenantQuery.trim().toLocaleLowerCase()),
  );

  const load = useCallback(async () => {
    const id = ++seq.current;
    setLoading(true);
    try {
      const data = await api.getCloudAdminOverview();
      if (id !== seq.current) return;
      setOverview(data);
      setRegistration(data.registration);
      setError("");
    } catch (e) {
      if (id !== seq.current) return;
      setError(String(e));
    } finally {
      if (id === seq.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    return () => {
      seq.current += 1;
    };
  }, [load]);

  async function act(key: string, action: () => Promise<void>) {
    if (busy) return;
    setBusy(key);
    setNotice(null);
    try {
      await action();
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function createInvite() {
    await act("invite", async () => {
      const created = await api.createCloudInvite();
      setInvite(created);
      setCopied(false);
      setNotice({ kind: "success", text: "已生成新邀请码，只显示这一次。" });
    });
  }

  async function setTenantStatus(tenant: CloudAdminTenant, status: "active" | "disabled") {
    await act("tenant-" + tenant.id, async () => {
      await api.setCloudTenantStatus(tenant.id, status);
      setConfirmBan(null);
      setNotice({
        kind: "success",
        text: status === "disabled" ? `已封禁 ${tenant.email}` : `已解封 ${tenant.email}`,
      });
      await load();
    });
  }

  async function saveRegistration() {
    await act("registration", async () => {
      await api.setCloudRegistration(registration);
      setNotice({ kind: "success", text: `注册方式已改为「${overview?.registration_label ?? registrationLabel(registration)}」` });
      await load();
    });
  }

  async function saveSite(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = site.trim();
    if (!trimmed) {
      setNotice({ kind: "error", text: "请填写站点域名" });
      return;
    }
    let cap: number | null = null;
    if (dailyCap.trim() !== "") {
      cap = Number(dailyCap);
      if (!Number.isInteger(cap) || cap < 1) {
        setNotice({ kind: "error", text: "每日上限需为正整数" });
        return;
      }
    }
    await act("site", async () => {
      await api.setCloudSiteLimit(trimmed, cap, siteStatus);
      setNotice({ kind: "success", text: `已更新 ${trimmed.toLowerCase()} 的站点配额` });
      setSite("");
      setDailyCap("200");
      setSiteStatus("open");
      await load();
    });
  }

  async function toggleMembership(next: boolean) {
    await act("membership-switch", async () => {
      await api.adminSetMembershipEnabled(next);
      setNotice({
        kind: "success",
        text: next
          ? "会员开关已开启：Free 按 1 个云端任务 / 3 个账号 / 每日 30 次执行。"
          : "会员开关已关闭：Free 沿用旧额度（10 任务 / 5 凭据 / 30 次）。",
      });
      await load();
    });
  }

  async function rotateKeys() {
    setConfirmRotate(false);
    await act("rotate", async () => {
      const result = await api.rotateCloudKeys();
      setNotice({
        kind: "success",
        text: `已把 ${result.rotated} 条密文重新封装到第 ${result.key_version} 版密钥`,
      });
      await load();
    });
  }

  async function resetUserPassword(tenant: CloudAdminTenant) {
    await act("reset-" + tenant.id, async () => {
      const temp = await api.setCloudUserPassword(tenant.id, "reset");
      setConfirmReset(null);
      setTempPassword(temp ? { email: tenant.email, password: temp } : null);
      setCopiedPassword(false);
      setNotice({
        kind: "success",
        text: temp ? `已重置 ${tenant.email} 的密码，临时密码只显示这一次。` : `已重置 ${tenant.email} 的密码。`,
      });
      await load();
    });
  }

  async function copyTempPassword() {
    if (!tempPassword) return;
    try {
      if (!navigator.clipboard?.writeText) {
        setNotice({ kind: "error", text: "当前环境不支持自动复制，请手动选中密码复制。" });
        return;
      }
      await navigator.clipboard.writeText(tempPassword.password);
      setCopiedPassword(true);
    } catch {
      setNotice({ kind: "error", text: "复制失败，请手动选中密码复制。" });
    }
  }

  async function changeOwnPassword(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (newPassword.length < 10) {
      setNotice({ kind: "error", text: "新密码至少 10 位" });
      return;
    }
    await act("own-password", async () => {
      await api.changeCloudAdminPassword(oldPassword, newPassword);
      setOldPassword("");
      setNewPassword("");
      setNotice({ kind: "success", text: "密码已修改，请用新密码重新登录。" });
      onSessionExpired?.();
    });
  }

  async function copyInvite() {
    if (!invite) return;
    try {
      if (!navigator.clipboard?.writeText) {
        setNotice({ kind: "error", text: "当前环境不支持自动复制，请手动选中链接复制。" });
        return;
      }
      await navigator.clipboard.writeText(invite.url);
      setCopied(true);
    } catch {
      setNotice({ kind: "error", text: "复制失败，请手动选中链接复制。" });
    }
  }

  return (
    <div className="cloud-admin">
      <nav className="cloud-admin-nav" aria-label="管理页面" role="tablist">
        {ADMIN_SECTIONS.map(({ id, label, icon: Icon }) => <button key={id} type="button" role="tab"
          aria-selected={section === id} aria-controls={"cloud-admin-" + id} onClick={() => setSection(id)}>
          <Icon size={15} aria-hidden="true" />{label}
          {id === "users" && overview && <span>{overview.tenants.filter((tenant) => !tenant.is_admin).length}</span>}
          {id === "membership" && overview?.business && <span>{overview.business.active_paid}</span>}
          {id === "orders" && overview?.business && overview.business.unmatched_pending > 0 && <span>{overview.business.unmatched_pending}</span>}
          {id === "audit" && overview && <span>{overview.audit.length}</span>}
        </button>)}
      </nav>
      {notice && (
        <p className={"cloud-msg cloud-msg-" + notice.kind} role={notice.kind === "error" ? "alert" : "status"}>
          {notice.text}
        </p>
      )}
      {error && <p className="secondary-alert" role="alert">{error}</p>}
      {loading && !overview && <div className="panel cloud-center-empty">正在读取管理信息…</div>}
      {error && !overview && !loading && <button className="btn btn-primary btn-sm" type="button" onClick={() => void load()}>重试读取管理信息</button>}
      {overview && (
        <>
          {(section === "membership" || section === "orders" || section === "codes" || section === "referrals" || section === "incidents") && (
            <MembershipAdmin section={section} overview={overview} onReload={load} onGoToPlatform={() => setSection("platform")} />
          )}
          {section === "overview" && <section className="cloud-admin-overview" id="cloud-admin-overview" role="tabpanel" aria-label="云端运营概览">
            <div className="cloud-admin-section-head"><div><p className="cloud-admin-eyebrow">运营状态</p><h2>服务运行情况</h2><p>先处理异常，再查看用户、配额和系统变更。</p></div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void load()} disabled={loading || !!busy}><RefreshCw size={14} aria-hidden="true" />{loading ? "刷新中…" : "刷新数据"}</button>
            </div>
            {overview.stats && <>
            <div className="cloud-admin-kpis">
              <article className="is-primary"><strong>{overview.stats.tenants}<small> / {overview.stats.active_tenants}</small></strong><span>注册用户 · 正常</span></article>
              <article><strong>{overview.stats.active_devices_24h}<small> / {overview.stats.devices}</small></strong><span>24 小时在线设备</span></article>
              <article><strong>{overview.stats.cloud_tasks}</strong><span>启用的云端任务</span></article>
              <article><strong>{overview.stats.runs_today}</strong><span>今日执行记录</span></article>
            </div>
            <details open className="cloud-admin-details">
              <summary>查看趋势、队列与商业细项</summary>
              <div className="cloud-admin-kpis">
                <article><strong>{overview.stats.new_tenants_7d}</strong><span>近 7 天新增用户</span></article>
                <article><strong>{overview.stats.runs_7d}</strong><span>近 7 天执行记录</span></article>
                <article className={overview.stats.failed_runs_7d ? "is-danger" : "is-quiet"}><strong>{overview.stats.failed_runs_7d}</strong><span>近 7 天失败</span></article>
                <article className={overview.stats.attention_runs_7d || overview.stats.due_jobs || overview.stats.failed_notifications ? "is-danger" : "is-quiet"}><strong>{overview.stats.attention_runs_7d + overview.stats.due_jobs + overview.stats.failed_notifications}</strong><span>需要处理 · 执行 / 队列 / 通知</span></article>
              </div>
            <div className="cloud-admin-trends">
              <section className="cloud-admin-chart"><div className="cloud-admin-subhead"><div><h3>每日执行{overview.trends?.length ? " · " + overview.trends.length + " 天" : ""}</h3><p>按北京时间统计</p></div>{overview.trends?.length ? <b>{overview.trends.reduce((total, day) => total + day.successful_runs, 0)}<small> 次成功 / {overview.trends.length} 天</small></b> : <span>暂无趋势数据</span>}</div><div role="list" aria-label="每日执行趋势">{(overview.trends ?? []).map((day) => {
                const max = Math.max(1, ...(overview.trends ?? []).map((item) => item.runs));
                return <div className="cloud-admin-trend-row" role="listitem" aria-label={day.day + "：共 " + day.runs + " 次，成功 " + day.successful_runs + " 次，失败 " + day.failed_runs + " 次"} key={day.day} title={`${day.runs} 次 · 成功 ${day.successful_runs} · 失败 ${day.failed_runs}`}>
                  <time>{day.day.slice(5)}</time><i><b style={{ width: `${day.runs * 100 / max}%` }} /></i><span>{day.runs}</span>
                </div>;
              })}</div></section>
              <aside><h3>需要关注</h3>
                <p>{overview.stats.due_jobs ? `${overview.stats.due_jobs} 个到期作业积压，最久 ${overview.stats.oldest_due_seconds} 秒` : "没有到期作业积压"}</p>
                <p>{overview.stats.failed_notifications} 条通知投递失败</p>
                <small>运行记录保留 90 天。旧版服务不返回趋势数据时，此区块会隐藏。</small>
              </aside>
            </div>
            {!!overview.workers?.length && <section className="cloud-admin-workers"><h3>后台循环</h3>{overview.workers.map((worker) => <div key={worker.name}>
              <span className={worker.up ? "cloud-worker-dot is-up" : "cloud-worker-dot"} />
              <strong>{worker.label ?? workerLabel(worker.name)}</strong><span>{worker.up ? "运行中" : "异常或尚未启动"}</span>
              <small>重启 {worker.restarts} · 错误 {worker.errors}{worker.last_poll_seconds == null ? " · 暂无轮询记录" : ` · 上次轮询 ${worker.last_poll_seconds} 秒前`}</small>
            </div>)}</section>}
            </details>
          </>}
          {overview.business && (
            <details className="cloud-admin-details">
              <summary>查看商业概览</summary>
              <section className="cloud-admin-chart">
                <div className="cloud-admin-subhead">
                  <div>
                    <h3>商业概览</h3>
                    <p>会员体系 · 开关{overview.membership_enabled ? "已开启" : "关闭时只展示，不限制旧用户"}</p>
                  </div>
                  <b>{yuan(overview.business.paid_30d_cents)} <small>实收（近 {overview.business.window_days ?? 30} 天）</small></b>
                </div>
                <div className="membership-admin-kpis">
                  <div><span>有效付费会员</span><strong>{overview.business.active_paid}</strong></div>
                  <div><span>新付费用户（30 天）</span><strong>{overview.business.new_paid_30d}</strong></div>
                  <div><span>退款</span><strong>{overview.business.refunds_30d} 笔 · {yuan(overview.business.refunds_30d_cents)}</strong></div>
                  <div><span>到期用户（7 天）</span><strong>{overview.business.expiring_7d}</strong></div>
                </div>
                <p className="membership-admin-note" style={{ padding: 0 }}>
                  套餐分布：{overview.business.plan_counts.length > 0
                    ? overview.business.plan_counts.map((p) => `${tierName(p.tier)} ${p.count}`).join(" · ")
                    : "暂无数据"}。
                  {overview.launch_gift && (
                    <> 首发赠送批次 <code>{overview.launch_gift.batch_key}</code> 已发放 {overview.launch_gift.granted} 人，失败 {overview.launch_gift.failed}。
                      {overview.launch_gift.last_at ? ` 最近 ${fmtDateTime(overview.launch_gift.last_at)}。` : ""}</>
                  )}
                </p>
                {(overview.business.conversion || overview.business.renewal) && (
                  <p className="membership-admin-note" style={{ padding: 0 }}>
                    转化与续费（近 {overview.business.window_days ?? 30} 天）：
                    {overview.business.conversion ? (
                      <>
                        免费→付费 {overview.business.conversion.rate_pct == null ? "—" : `${overview.business.conversion.rate_pct}%`}
                        （窗口内首次付费 {overview.business.conversion.paid_users} / 窗口初免费普通账号 {overview.business.conversion.free_base}）；
                      </>
                    ) : (
                      <>免费→付费：当前云端版本未提供；</>
                    )}
                    {overview.business.renewal ? (
                      <>
                        到期续费 {overview.business.renewal.rate_pct == null ? "—" : `${overview.business.renewal.rate_pct}%`}
                        （到期后再次付费 {overview.business.renewal.renewed_users} / 窗口内到期 {overview.business.renewal.expired_users}，流失 {overview.business.renewal.churned_users} 人）。
                      </>
                    ) : (
                      <>到期续费：当前云端版本未提供。</>
                    )}
                  </p>
                )}
                {overview.business.capacity && (
                  <p className="membership-admin-note" style={{ padding: 0 }}>
                    容量（近 7 天）：执行量 {overview.business.capacity.runs_today}（今日） / {overview.business.capacity.runs_7d}（7 天）；
                    队列逾期 {overview.business.capacity.due_jobs} 个、最久 {overview.business.capacity.oldest_due_seconds} 秒；
                    作业完成延迟均值 {overview.business.capacity.job_latency_avg_secs == null ? "未采集" : `${overview.business.capacity.job_latency_avg_secs} 秒`}；
                    重试率 {overview.business.capacity.retry_rate_pct == null ? "—" : `${overview.business.capacity.retry_rate_pct}%`}；
                    套餐使用率 {overview.business.capacity.plan_utilization_pct == null ? "—" : `${overview.business.capacity.plan_utilization_pct}%`}；
                    站点饱和度 {overview.business.capacity.site_saturation_pct == null
                      ? "—"
                      : `${overview.business.capacity.busiest_site ?? ""} ${overview.business.capacity.site_saturation_pct}%`}。
                    成本：存储成本 {overview.business.capacity.storage_cost}、执行成本 {overview.business.capacity.compute_cost}。
                  </p>
                )}
              </section>
            </details>
            )}
          </section>}
          {section === "users" && <section id="cloud-admin-users" role="tabpanel" aria-label="用户与邀请">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">账户运营</p><h2>租户与邀请</h2><p>管理注册用户、邀请入口和账号状态。</p></div>
              <button
                className="btn btn-ghost btn-sm"
                type="button"
                onClick={() => void load()}
                disabled={loading || !!busy}
              >
                <RefreshCw size={14} aria-hidden="true" />刷新管理
              </button>
            </div>
            <div className="cloud-admin-invite">
              <button
                className="btn btn-primary btn-sm"
                type="button"
                onClick={() => void createInvite()}
                disabled={!!busy}
              >
                {busy === "invite" ? "生成中…" : "生成邀请码"}
              </button>
              {invite && (
                <div className="cloud-admin-code" role="status">
                  <strong>{invite.code}</strong>
                  <code>{invite.url}</code>
                  <small>{invite.expires_in_days} 天内有效，只显示这一次；注册一次后作废。</small>
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copyInvite()}>
                    {copied ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                    {copied ? "已复制" : "复制链接"}
                  </button>
                </div>
              )}
            </div>
            {tempPassword && (
              <div className="cloud-admin-code" role="status">
                <strong>{tempPassword.email} 的临时密码</strong>
                <code>{tempPassword.password}</code>
                <small>只显示这一次；该用户的旧登录已失效，登录后请立即修改密码。</small>
                <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copyTempPassword()}>
                  {copiedPassword ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                  {copiedPassword ? "已复制" : "复制密码"}
                </button>
              </div>
            )}
            <div className="cloud-admin-list-tools">
              <label className="cloud-admin-search">
                <span>搜索用户</span>
                <input
                  type="search"
                  value={tenantQuery}
                  onChange={(event) => setTenantQuery(event.target.value)}
                  placeholder="邮箱、编号、角色或来源"
                  aria-label="搜索用户"
                />
              </label>
              <span className="cloud-admin-count">{visibleTenants.length} / {overview.tenants.length} 个用户</span>
            </div>
            {overview.tenants.length === 0 && <p className="cloud-center-empty">还没有租户。</p>}
            {overview.tenants.length > 0 && visibleTenants.length === 0 && <p className="cloud-center-empty">没有匹配的用户。</p>}
            {visibleTenants.map((tenant) => (
              <div className="cloud-list-row" key={tenant.id}>
                <div>
                  <strong>{tenant.email}</strong>
                  <small>
                    #{tenant.id} · {tenant.is_admin ? "管理员" : "用户"} · 创建于 {time(tenant.created_at)}
                    {tenant.source ? ` · ${tenant.source_label ?? sourceLabel(tenant.source)}` : ""}
                  </small>
                </div>
                <span className={"tag" + (tenant.status === "active" ? " tag-online" : "")}>
                  {tenant.status_label ?? (tenant.status === "active" ? "正常" : "已封禁")}
                </span>
                {!tenant.is_admin && (
                  <button
                    className="btn btn-ghost btn-sm"
                    type="button"
                    disabled={!!busy}
                    onClick={() => setConfirmReset(tenant)}
                  >
                    重置密码
                  </button>
                )}
                {!tenant.is_admin && (
                  <button
                    className="btn btn-ghost btn-sm"
                    type="button"
                    disabled={!!busy}
                    onClick={() =>
                      tenant.status === "active"
                        ? setConfirmBan(tenant)
                        : void setTenantStatus(tenant, "active")
                    }
                  >
                    {tenant.status === "active" ? "封禁" : "解封"}
                  </button>
                )}
              </div>
            ))}
          </div>
          </section>}

          {section === "platform" && <section id="cloud-admin-platform" className="cloud-admin-platform" role="tabpanel" aria-label="平台设置">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head"><div><p className="cloud-admin-eyebrow">会员开关</p><h2>灰度与开关</h2><p>会员功能默认关闭；关闭时 Free 沿用旧额度（10 任务 / 5 凭据），打开后 Free 变为 1 任务 / 3 账号 / 30 次每日执行。</p></div>
              <span className={"tag" + (overview.membership_enabled ? " tag-online" : "")}>{overview.membership_enabled ? "已开启" : "关闭（默认）"}</span>
            </div>
            <div className="cloud-admin-form">
              <button
                className="btn btn-sm"
                type="button"
                disabled={!!busy}
                onClick={() => void toggleMembership(!overview.membership_enabled)}
              >
                {busy === "membership-switch" ? "保存中…" : overview.membership_enabled ? "关闭会员开关" : "开启会员开关"}
              </button>
            </div>
            <p className="cloud-admin-hint">
              新注册用户注册赠 1 个月 Starter 仅在开关打开时生效。完整会员运营入口在「会员管理」「订单与对账」「兑换码与赠送」分区。
            </p>
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head"><div><p className="cloud-admin-eyebrow">访问控制</p><h2>注册方式</h2><p>决定新用户如何进入云端服务。</p></div></div>
            <p className="cloud-admin-hint">
              当前：{overview.registration_label ?? registrationLabel(overview.registration)}。开放注册需要先配置系统发信邮箱。
            </p>
            <div className="cloud-admin-form">
              <label htmlFor="cloud-admin-registration">
                注册方式
                <select
                  id="cloud-admin-registration"
                  value={registration}
                  onChange={(event) => setRegistration(event.target.value)}
                >
                  <option value="invite">邀请制</option>
                  <option value="open" disabled={!overview.smtp_configured}>
                    开放注册
                  </option>
                  <option value="closed">关闭注册</option>
                </select>
              </label>
              <button
                className="btn btn-sm"
                type="button"
                disabled={!!busy || registration === overview.registration}
                onClick={() => void saveRegistration()}
              >
                保存
              </button>
            </div>
            {!overview.smtp_configured && (
              <p className="cloud-admin-hint">未配置 TIMERBOX_SMTP_URL / TIMERBOX_SMTP_FROM，暂不能开放注册。</p>
            )}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <h2>站点配额</h2>
            <p className="cloud-admin-hint">
              同一个站点一天最多被云端访问多少次（全站所有租户合计）。暂停后该站点的云端任务会直接失败。
            </p>
            {overview.sites.length === 0 && <p className="cloud-center-empty">还没有站点被云端访问过。</p>}
            {overview.sites.map((row) => (
              <div className="cloud-list-row" key={row.site}>
                <div>
                  <strong>{row.site}</strong>
                  <small>
                    今日已用 {row.used_today} 次 · 每日上限 {row.daily_cap} 次
                  </small>
                </div>
                <span className={"tag" + (row.status === "open" ? " tag-online" : "")}>
                  {row.status_label ?? (row.status === "open" ? "正常" : "已暂停")}
                </span>
              </div>
            ))}
            <form className="cloud-admin-form" onSubmit={(event) => void saveSite(event)}>
              <label htmlFor="cloud-admin-site">
                站点域名
                <input
                  id="cloud-admin-site"
                  placeholder="如 api.example.com"
                  value={site}
                  onChange={(event) => setSite(event.target.value)}
                  required
                />
              </label>
              <label htmlFor="cloud-admin-cap">
                每日上限
                <input
                  id="cloud-admin-cap"
                  type="number"
                  min={1}
                  max={100_000}
                  value={dailyCap}
                  onChange={(event) => setDailyCap(event.target.value)}
                />
              </label>
              <label htmlFor="cloud-admin-site-status">
                状态
                <select
                  id="cloud-admin-site-status"
                  value={siteStatus}
                  onChange={(event) => setSiteStatus(event.target.value)}
                >
                  <option value="open">正常</option>
                  <option value="paused">暂停</option>
                </select>
              </label>
              <button className="btn btn-sm" type="submit" disabled={!!busy}>
                {busy === "site" ? "保存中…" : "设置"}
              </button>
            </form>
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <h2>密钥轮换</h2>
            <p className="cloud-admin-hint">
              当前凭据密钥版本：<b>{overview.key_version}</b>
              。轮换会把所有凭据与通知渠道的密文重新封装到下一版密钥，期间不需要停机；建议每 3 到 6 个月做一次。
            </p>
            <button
              className="btn btn-sm"
              type="button"
              disabled={!!busy}
              onClick={() => setConfirmRotate(true)}
            >
              {busy === "rotate" ? "轮换中…" : "轮换密钥"}
            </button>
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <h2>修改我的密码</h2>
            <p className="cloud-admin-hint">
              新密码至少 10 位。保存后服务端会吊销全部登录会话，这台电脑也需要用新密码重新登录。
            </p>
            <form className="cloud-admin-form" onSubmit={(event) => void changeOwnPassword(event)}>
              <label htmlFor="cloud-admin-own-old">
                当前密码
                <input
                  id="cloud-admin-own-old"
                  type="password"
                  autoComplete="current-password"
                  value={oldPassword}
                  onChange={(event) => setOldPassword(event.target.value)}
                  required
                />
              </label>
              <label htmlFor="cloud-admin-own-new">
                新密码
                <input
                  id="cloud-admin-own-new"
                  type="password"
                  autoComplete="new-password"
                  minLength={10}
                  value={newPassword}
                  onChange={(event) => setNewPassword(event.target.value)}
                  required
                />
              </label>
              <button className="btn btn-sm" type="submit" disabled={!!busy}>
                {busy === "own-password" ? "保存中…" : "修改密码"}
              </button>
            </form>
          </div>
          </section>}

          {section === "audit" && <section id="cloud-admin-audit" role="tabpanel" aria-label="安全审计">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head"><div><p className="cloud-admin-eyebrow">变更记录</p><h2>最近审计</h2><p>查看管理员对注册、租户、站点和密钥做过的操作。</p></div></div>
            {overview.audit.length === 0 && <p className="cloud-center-empty">还没有记录。</p>}
            {overview.audit.map((row, index) => (
              <div className="cloud-list-row" key={`${row.at}-${index}`}>
                <div>
                  <strong>{row.action_label ?? actionLabel(row.action)}</strong>
                  <small>
                    {time(row.at)} · 操作者 {row.actor}
                    {row.tenant_id != null ? ` · 租户 #${row.tenant_id}` : ""}
                  </small>
                  <small>{row.detail_label ?? auditDetailLabel(row.detail)}</small>
                </div>
              </div>
            ))}
          </div>
          </section>}
        </>
      )}

      {confirmBan && (
        <ConfirmDialog
          title={`封禁 ${confirmBan.email}？`}
          confirmLabel="确认封禁"
          busy={busy === "tenant-" + confirmBan.id}
          onCancel={() => setConfirmBan(null)}
          onConfirm={() => void setTenantStatus(confirmBan, "disabled")}
        >
          <p>封禁后该租户会立即退出登录，现有会话与设备令牌都会失效，云端任务不再执行。</p>
        </ConfirmDialog>
      )}
      {confirmReset && (
        <ConfirmDialog
          title={`重置 ${confirmReset.email} 的密码？`}
          confirmLabel="确认重置"
          busy={busy === "reset-" + confirmReset.id}
          onCancel={() => setConfirmReset(null)}
          onConfirm={() => void resetUserPassword(confirmReset)}
        >
          <p>系统会生成一个临时密码并只显示这一次，该用户现有的登录会话会立即失效。</p>
        </ConfirmDialog>
      )}
      {confirmRotate && (
        <ConfirmDialog
          title="轮换云端密钥？"
          confirmLabel="确认轮换"
          onCancel={() => setConfirmRotate(false)}
          onConfirm={() => void rotateKeys()}
        >
          <p>系统会重新封装所有凭据与通知渠道的密文到下一版密钥，并将结果写入审计记录。</p>
        </ConfirmDialog>
      )}
    </div>
  );
}
