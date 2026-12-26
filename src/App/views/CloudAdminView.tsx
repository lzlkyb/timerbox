import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import { Activity, Check, CloudOff, Copy, Crown, ExternalLink, Gauge, ReceiptText, RefreshCw, Share2, ServerCog, Ticket, Users } from "lucide-react";
import { api, type CloudAdminInvite, type CloudAdminOverview, type CloudAdminTenant } from "../../api";
import { actionLabel, auditDetailLabel, sourceLabel } from "../../api/labels";
import ConfirmDialog from "../../ConfirmDialog";
import MembershipAdmin from "./MembershipAdmin";
import AdminSwitch from "./AdminSwitch";
import AdminOverview from "./AdminOverview";
import "./admin.css";
import { fmtDate, tierName } from "./membershipModel";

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
  { id: "referrals", label: "推荐运营", icon: Share2 },
  { id: "incidents", label: "补偿管理", icon: CloudOff },
  { id: "platform", label: "平台设置", icon: ServerCog },
  { id: "audit", label: "安全审计", icon: Activity },
];

function countBadge(label: string, count: number) {
  const full = label + " " + count;
  return <span title={full} aria-label={full}>{count > 999 ? "999+" : count}</span>;
}

/** 云端管理员分区：租户与邀请、注册方式、站点配额、密钥轮换、最近审计。 */
export default function CloudAdminView({ onSessionExpired, onRefresh, openReport }: {
  onSessionExpired?: () => void;
  onRefresh: () => void;
  openReport: (filters: Record<string, string>) => void;
}) {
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
  const [actionsFor, setActionsFor] = useState<number | null>(null);
  const [statusFilter, setStatusFilter] = useState("");
  const [auditQuery, setAuditQuery] = useState("");
  const [auditTenant, setAuditTenant] = useState<number | null>(null);
  const [auditAction, setAuditAction] = useState("");
  const [target, setTarget] = useState("");
  const [platform, setPlatform] = useState("access");
  const [onlyLimited, setOnlyLimited] = useState(false);
  const [siteQuery, setSiteQuery] = useState("");
  const nav = useRef<HTMLElement>(null);
  const siteInput = useRef<HTMLInputElement>(null);
  const seq = useRef(0);
  const visibleTenants = (overview?.tenants ?? []).filter(t =>
    (!statusFilter || (statusFilter === "suspended" ? t.suspended : t.status === statusFilter)) &&
    [t.email, "#" + t.id, t.is_admin ? "管理员" : "用户", t.source_label ?? (t.source && sourceLabel(t.source)), tierName(t.tier ?? t.plan ?? "")]
      .join(" ").toLowerCase().includes(tenantQuery.trim().toLowerCase()),
  );
  const audit = (overview?.audit ?? []).filter(row =>
    (auditTenant === null || row.tenant_id === auditTenant) && (!auditAction || row.action === auditAction) &&
    [row.actor, row.tenant_id == null ? "" : "#" + row.tenant_id, row.action_label ?? actionLabel(row.action), row.detail_label ?? auditDetailLabel(row.detail)]
      .join(" ").toLowerCase().includes(auditQuery.trim().toLowerCase()),
  );
  const sites = (overview?.sites ?? []).filter(row =>
    (!onlyLimited || row.status === "paused" || row.used_today >= row.daily_cap) &&
    row.site.toLowerCase().includes(siteQuery.trim().toLowerCase()),
  );

  function open(next: AdminSection, filter = "") {
    if (next !== section) setNotice(null);
    if (next === "platform" && filter) {
      setPlatform(filter);
      setSiteQuery("");
      setOnlyLimited(filter === "sites");
    }
    setTarget(filter);
    setSection(next);
    const scroller = nav.current?.closest<HTMLElement>(".app-main");
    if (scroller) scroller.scrollTop = 0;
  }

  function browseSections(event: React.KeyboardEvent<HTMLElement>) {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const tabs = [...event.currentTarget.querySelectorAll<HTMLButtonElement>("[role=tab]")];
    const index = tabs.findIndex(tab => tab === event.target);
    if (index < 0) return;
    let next: HTMLButtonElement;
    if (event.key === "Home") next = tabs[0];
    else if (event.key === "End") next = tabs[tabs.length - 1];
    else if (event.key === "ArrowRight") next = tabs[(index + 1) % tabs.length];
    else if (event.key === "ArrowLeft") next = tabs[(index + tabs.length - 1) % tabs.length];
    else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      // 按实际行位置导航，兼容侧栏、两行与三行，避免复制 CSS 断点。
      const current = tabs[index];
      const rows = [...new Set(tabs.map(tab => tab.offsetTop))];
      const delta = event.key === "ArrowDown" ? 1 : -1;
      const top = rows[(rows.indexOf(current.offsetTop) + delta + rows.length) % rows.length];
      const center = (tab: HTMLElement) => tab.offsetLeft + tab.offsetWidth / 2;
      const distance = (tab: HTMLElement) => Math.abs(center(tab) - center(current));
      next = tabs.filter(tab => tab.offsetTop === top).sort((a, b) => distance(a) - distance(b))[0];
    } else return;
    event.preventDefault();
    // 部分分区会请求数据并重建表单，仅在回车、空格或点击时切换。
    next.focus();
  }

  function refresh() {
    onRefresh();
    void load();
  }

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
      setNotice({ kind: "success", text: `注册方式已改为「${registrationLabel(registration)}」` });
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
      setSiteQuery("");
      setOnlyLimited(false);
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
      const scroller = nav.current?.closest<HTMLElement>(".app-main");
      if (scroller) scroller.scrollTop = 0;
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
    <div className="cloud-admin" id="cloud-panel-admin">
      <nav ref={nav} className="cloud-admin-nav" aria-label="管理页面" role="tablist" onKeyDown={browseSections}>
        {ADMIN_SECTIONS.map(({ id, label, icon: Icon }) => <button key={id} type="button" role="tab"
          tabIndex={section === id ? 0 : -1}
          aria-selected={section === id} aria-controls={"cloud-admin-" + id} onClick={() => open(id)} title={label}>
          <Icon size={15} aria-hidden="true" />{label}
          {id === "users" && overview && countBadge("普通用户", overview.tenants.filter(t => !t.is_admin).length)}
          {id === "membership" && overview?.business && countBadge("有效付费会员", overview.business.active_paid)}
          {id === "orders" && overview?.business && overview.business.unmatched_pending > 0 && countBadge("待认领流水", overview.business.unmatched_pending)}
          {id === "audit" && overview && countBadge("审计记录", overview.audit.length)}
        </button>)}
      </nav>
      {notice && (
        <p className={"cloud-msg cloud-msg-" + notice.kind} role={notice.kind === "error" ? "alert" : "status"}>
          {notice.text}
        </p>
      )}
      {error && <p className="secondary-alert" role="alert">{error}{overview && " · 以下为上次获取的数据"}</p>}
      {loading && !overview && <div className="panel cloud-center-empty">正在读取管理信息…</div>}
      {error && !overview && !loading && <button className="btn btn-primary btn-sm" type="button" onClick={refresh}>重试读取管理信息</button>}
      {overview && (
        <>
          {(section === "membership" || section === "orders" || section === "codes" || section === "referrals" || section === "incidents") && (
            <MembershipAdmin section={section} overview={overview} onReload={load} target={target} onGoToPlatform={() => open("platform", "access")} />
          )}
          {section === "overview" && <AdminOverview overview={overview} loading={loading || !!busy} refresh={refresh} open={open} openReport={openReport} />}
          {section === "users" && <section id="cloud-admin-users" role="tabpanel" aria-label="用户与邀请">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div><p className="cloud-admin-eyebrow">账户运营</p><h2>租户与邀请</h2><p>查看账号、会员权益和关联记录。</p></div>
              <button
                className="btn btn-primary btn-sm"
                type="button"
                onClick={() => void createInvite()}
                disabled={!!busy}
              >
                {busy === "invite" ? "生成中…" : "生成邀请码"}
              </button>
              <button
                className="btn btn-ghost btn-sm"
                type="button"
                onClick={refresh}
                disabled={loading || !!busy}
              >
                <RefreshCw size={14} aria-hidden="true" />刷新管理
              </button>
            </div>
              {invite && (
                <div className="cloud-admin-invite"><div className="cloud-admin-code" role="status">
                  <strong>{invite.code}</strong>
                  <code>{invite.url}</code>
                  <small>{invite.expires_in_days} 天内有效，只显示这一次；注册一次后作废。</small>
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copyInvite()}>
                    {copied ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                    {copied ? "已复制" : "复制链接"}
                  </button>
                </div></div>
              )}
            {tempPassword && (
              <div className="cloud-admin-code" role="status">
                <strong>{tempPassword.email} 的临时密码</strong>
                <code>{tempPassword.password}</code>
                <small>只显示这一次；该用户的旧登录已失效，登录后请立即修改密码。</small>
                <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copyTempPassword()}>
                  {copiedPassword ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                  {copiedPassword ? "已复制" : "复制密码"}
                </button>
                <button className="btn btn-ghost btn-sm" onClick={() => setTempPassword(null)}>收起并清除密码</button>
              </div>
            )}
            <div className="cloud-admin-list-tools">
              <label className="cloud-admin-search">
                <span>搜索用户</span>
                <input
                  type="search"
                  value={tenantQuery}
                  onChange={(event) => setTenantQuery(event.target.value)}
                  placeholder="邮箱、编号、套餐或来源"
                  aria-label="搜索用户"
                />
              </label>
              <select aria-label="账号筛选" value={statusFilter} onChange={e => setStatusFilter(e.target.value)}>
                <option value="">全部账号</option><option value="active">正常</option><option value="disabled">已封禁</option><option value="suspended">权益暂停</option>
              </select>
              {(tenantQuery || statusFilter) && <button className="btn btn-ghost btn-sm" onClick={() => { setStatusFilter(""); setTenantQuery(""); }}>清空</button>}
              <span className="cloud-admin-count">{visibleTenants.length} / {overview.tenants.length} 个用户</span>
            </div>
            {overview.tenants.length === 0 && <p className="cloud-center-empty">还没有租户。</p>}
            {overview.tenants.length > 0 && visibleTenants.length === 0 && <p className="cloud-center-empty">没有匹配的用户。</p>}
            {visibleTenants.map((tenant) => (
              <Fragment key={tenant.id}>
              <div className="cloud-list-row admin-user">
                <div>
                  <strong>{tenant.email}</strong>
                  <small className="admin-entitlement">
                    {tenant.tier || tenant.plan ? tierName(tenant.tier ?? tenant.plan!) : "未提供套餐"}
                    {tenant.suspended && " · 权益暂停"}
                    {tenant.current_period_end ? " · " + fmtDate(tenant.current_period_end) + " 到期" : ""}
                  </small>
                  <small>
                    #{tenant.id} · {tenant.is_admin ? "管理员" : "用户"} · 创建于 {time(tenant.created_at)}
                    {tenant.source ? ` · ${tenant.source_label ?? sourceLabel(tenant.source)}` : ""}
                  </small>
                </div>
                <span className={"tag" + (tenant.status === "active" ? " tag-online" : "")}>
                  {tenant.status_label ?? (tenant.status === "active" ? "正常" : "已封禁")}
                </span>
                <div className="admin-actions">
                  <button className="btn btn-ghost btn-sm" onClick={() => open("membership", tenant.email)}>权益</button>
                  <button className="btn btn-ghost btn-sm" onClick={() => open("orders", tenant.email)}>订单</button>
                  <button className="btn btn-ghost btn-sm" onClick={() => {
                    setAuditTenant(tenant.id); setAuditQuery(""); setAuditAction(""); open("audit");
                  }}>审计</button>
                  {!tenant.is_admin && <button className="btn btn-ghost btn-sm" aria-expanded={actionsFor === tenant.id}
                    onClick={() => setActionsFor(actionsFor === tenant.id ? null : tenant.id)}>账号操作</button>}
                </div>
              </div>
              {!tenant.is_admin && actionsFor === tenant.id && (
                <div className="admin-sensitive">
                  <span>{tenant.email}</span>
                  <button className="btn btn-ghost btn-sm" disabled={!!busy} onClick={() => setConfirmReset(tenant)}>重置密码</button>
                  <button className="btn btn-ghost btn-sm" disabled={!!busy}
                    onClick={() => tenant.status === "active" ? setConfirmBan(tenant) : void setTenantStatus(tenant, "active")}>
                    {tenant.status === "active" ? "封禁" : "解封"}
                  </button>
                </div>
              )}
              </Fragment>
            ))}
          </div>
          </section>}

          {section === "platform" && <section id="cloud-admin-platform" className="cloud-admin-platform" role="tabpanel" aria-label="平台设置">
          <AdminSwitch label="平台操作" value={platform} onChange={setPlatform}
            options={[["access", "注册与会员"], ["sites", "站点配额"], ["security", "密码与密钥"]]} />
          <div className="panel cloud-list cloud-admin-panel" hidden={platform !== "access"}>
            <div className="cloud-admin-panel-head"><div><p className="cloud-admin-eyebrow">会员开关</p><h2>灰度与开关</h2><p>会员功能默认关闭；关闭时 Free 沿用旧额度（10 任务 / 5 凭据），打开后 Free 变为 1 任务 / 3 账号 / 30 次每日执行。</p></div>
              <span className={"tag" + (overview.membership_enabled ? " tag-online" : "")}>{overview.membership_enabled == null ? "服务端未提供" : overview.membership_enabled ? "已开启" : "关闭（默认）"}</span>
            </div>
            <div className="cloud-admin-form">
              <button
                className="btn btn-sm"
                type="button"
                disabled={!!busy || overview.membership_enabled == null}
                onClick={() => void toggleMembership(!overview.membership_enabled)}
              >
                {busy === "membership-switch" ? "保存中…" : overview.membership_enabled ? "关闭会员开关" : "开启会员开关"}
              </button>
            </div>
            <p className="cloud-admin-hint">
              新注册用户注册赠 1 个月 Starter 仅在开关打开时生效。完整会员运营入口在「会员管理」「订单与对账」「兑换码与赠送」分区。
            </p>
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={platform !== "access"}>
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

          <div className="panel cloud-list cloud-admin-panel" hidden={platform !== "sites"}>
            <h2>站点配额</h2>
            <p className="cloud-admin-hint">
              同一个站点一天最多被云端访问多少次（全站所有租户合计）。暂停后该站点的云端任务会直接失败。
            </p>
            {overview.sites.length === 0 && <p className="cloud-center-empty">还没有站点被云端访问过。</p>}
            <div className="cloud-admin-list-tools">
              <input type="search" aria-label="搜索站点" placeholder="搜索域名" value={siteQuery} onChange={e => setSiteQuery(e.target.value)} />
              <label className="membership-inline-check"><input type="checkbox" checked={onlyLimited} onChange={e => setOnlyLimited(e.target.checked)} />仅暂停或达限</label>
              <span>{sites.length} / {overview.sites.length} 个站点</span>
            </div>
            {overview.sites.length > 0 && !sites.length && <p className="cloud-center-empty">没有匹配的站点。</p>}
            {sites.map((row) => (
              <div className="cloud-list-row" key={row.site}>
                <div>
                  <strong>{row.site}</strong>
                  <progress value={row.used_today} max={row.daily_cap} aria-label={row.site + " 今日用量"} />
                  <small>
                    今日已用 {row.used_today} 次 · 每日上限 {row.daily_cap} 次
                  </small>
                </div>
                <span className={"tag" + (row.status === "open" ? " tag-online" : "")}>
                  {row.status_label ?? (row.status === "open" ? "正常" : "已暂停")}
                </span>
                <button className="btn btn-ghost btn-sm" disabled={!!busy} onClick={() => {
                  setSite(row.site); setDailyCap(String(row.daily_cap)); setSiteStatus(row.status); siteInput.current?.focus();
                }}>编辑配额</button>
              </div>
            ))}
            <form className="cloud-admin-form" onSubmit={(event) => void saveSite(event)}>
              <label htmlFor="cloud-admin-site">
                站点域名
                <input
                  ref={siteInput} id="cloud-admin-site"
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

          <div className="panel cloud-list cloud-admin-panel" hidden={platform !== "security"}>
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

          <div className="panel cloud-list cloud-admin-panel" hidden={platform !== "security"}>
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
            <div className="cloud-admin-panel-head">
              <div><h2>最近审计</h2><p>本地筛选最近 {overview.audit.length} 条。网页报表仅沿用租户筛选。</p></div>
              <button className="btn btn-ghost btn-sm" onClick={() => openReport({
                section: "audit", days: "180", ...(auditTenant == null ? {} : { tenant: String(auditTenant) }),
              })}><ExternalLink size={14} />近 180 天网页报表</button>
              <button className="btn btn-ghost btn-sm" onClick={refresh} disabled={loading}>刷新记录</button>
            </div>
            <div className="cloud-admin-list-tools">
              <input type="search" aria-label="搜索审计" placeholder="操作者、租户编号或详情" value={auditQuery} onChange={e => setAuditQuery(e.target.value)} />
              <select aria-label="审计操作" value={auditAction} onChange={e => setAuditAction(e.target.value)}>
                <option value="">全部操作</option>
                {[...new Map(overview.audit.map(r => [r.action, r.action_label ?? actionLabel(r.action)]))].map(([id, label]) => <option value={id} key={id}>{label}</option>)}
              </select>
              {auditTenant != null && <span>租户 #{auditTenant}</span>}
              {(auditTenant != null || auditQuery || auditAction) && <button className="btn btn-ghost btn-sm" onClick={() => { setAuditTenant(null); setAuditAction(""); setAuditQuery(""); }}>清空</button>}
              <span>{audit.length} / {overview.audit.length} 条</span>
            </div>
            {!audit.length && <p className="cloud-center-empty">最近记录中没有匹配项。</p>}
            {audit.map((row, index) => (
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
