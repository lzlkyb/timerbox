import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Copy, RefreshCw } from "lucide-react";
import { api, type CloudAdminInvite, type CloudAdminOverview, type CloudAdminTenant } from "../../api";
import ConfirmDialog from "../../ConfirmDialog";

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

/** 云端管理员分区：租户与邀请、注册方式、站点配额、密钥轮换、最近审计。 */
export default function CloudAdminView() {
  const [overview, setOverview] = useState<CloudAdminOverview | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState("");
  const [notice, setNotice] = useState<Notice | null>(null);
  const [invite, setInvite] = useState<CloudAdminInvite | null>(null);
  const [copied, setCopied] = useState(false);
  const [confirmBan, setConfirmBan] = useState<CloudAdminTenant | null>(null);
  const [confirmRotate, setConfirmRotate] = useState(false);
  const [registration, setRegistration] = useState("invite");
  const [site, setSite] = useState("");
  const [dailyCap, setDailyCap] = useState("200");
  const [siteStatus, setSiteStatus] = useState("open");
  const seq = useRef(0);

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
      setDailyCap("200");
      setSiteStatus("open");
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
      {notice && (
        <p className={"cloud-msg cloud-msg-" + notice.kind} role="status">
          {notice.text}
        </p>
      )}
      {error && <p className="secondary-alert" role="alert">{error}</p>}
      {loading && !overview && <div className="panel cloud-center-empty">正在读取管理信息…</div>}
      {overview && (
        <>
          {overview.stats && <section className="cloud-admin-overview" aria-label="云端运营指标">
            <div className="cloud-admin-kpis">
              <article><strong>{overview.stats.tenants}</strong><span>注册用户 · {overview.stats.active_tenants} 正常</span></article>
              <article><strong>{overview.stats.new_tenants_7d}</strong><span>近 7 天新增</span></article>
              <article><strong>{overview.stats.active_devices_24h} / {overview.stats.devices}</strong><span>近 24 小时在线设备</span></article>
              <article><strong>{overview.stats.cloud_tasks}</strong><span>启用云端任务</span></article>
              <article><strong>{overview.stats.runs_today}</strong><span>今日执行</span></article>
              <article><strong>{overview.stats.runs_7d}</strong><span>近 7 天执行</span></article>
              <article><strong>{overview.stats.failed_runs_7d}</strong><span>近 7 天失败</span></article>
              <article><strong>{overview.stats.attention_runs_7d}</strong><span>近 7 天需处理</span></article>
            </div>
            <div className="cloud-admin-trends">
              <section><h3>每日执行 · 14 天</h3>{(overview.trends ?? []).map((day) => {
                const max = Math.max(1, ...(overview.trends ?? []).map((item) => item.runs));
                return <div className="cloud-admin-trend-row" key={day.day} title={`${day.runs} 次 · 成功 ${day.successful_runs} · 失败 ${day.failed_runs}`}>
                  <time>{day.day.slice(5)}</time><i><b style={{ width: `${day.runs * 100 / max}%` }} /></i><span>{day.runs}</span>
                </div>;
              })}</section>
              <aside><h3>需要关注</h3>
                <p>{overview.stats.due_jobs ? `${overview.stats.due_jobs} 个到期作业积压，最久 ${overview.stats.oldest_due_seconds} 秒` : "没有到期作业积压"}</p>
                <p>{overview.stats.failed_notifications} 条通知投递失败</p>
                <small>运行记录保留 90 天。旧版服务不返回趋势数据时，此区块会隐藏。</small>
              </aside>
            </div>
            {!!overview.workers?.length && <section className="cloud-admin-workers"><h3>后台循环</h3>{overview.workers.map((worker) => <div key={worker.name}>
              <span className={worker.up ? "cloud-worker-dot is-up" : "cloud-worker-dot"} />
              <strong>{worker.name}</strong><span>{worker.up ? "运行中" : "异常或尚未启动"}</span>
              <small>重启 {worker.restarts} · 错误 {worker.errors}{worker.last_poll_seconds == null ? " · 暂无轮询记录" : ` · 上次轮询 ${worker.last_poll_seconds} 秒前`}</small>
            </div>)}</section>}
          </section>}
          <div className="panel cloud-list cloud-admin-panel">
            <h2>
              租户与邀请
              <button
                className="btn btn-ghost btn-sm"
                type="button"
                onClick={() => void load()}
                disabled={loading || !!busy}
              >
                <RefreshCw size={14} aria-hidden="true" />刷新管理
              </button>
            </h2>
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
            {overview.tenants.length === 0 && <p className="cloud-center-empty">还没有租户。</p>}
            {overview.tenants.map((tenant) => (
              <div className="cloud-list-row" key={tenant.id}>
                <div>
                  <strong>{tenant.email}</strong>
                  <small>
                    #{tenant.id} · {tenant.is_admin ? "管理员" : "用户"} · 创建于 {time(tenant.created_at)}
                  </small>
                </div>
                <span className={"tag" + (tenant.status === "active" ? " tag-online" : "")}>
                  {tenant.status === "active" ? "正常" : "已封禁"}
                </span>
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

          <div className="panel cloud-list cloud-admin-panel">
            <h2>注册方式</h2>
            <p className="cloud-admin-hint">
              当前：{registrationLabel(overview.registration)}。开放注册需要先配置系统发信邮箱。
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
                  {row.status === "open" ? "正常" : "已暂停"}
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
            <h2>最近审计</h2>
            {overview.audit.length === 0 && <p className="cloud-center-empty">还没有记录。</p>}
            {overview.audit.map((row, index) => (
              <div className="cloud-list-row" key={`${row.at}-${index}`}>
                <div>
                  <strong>{row.action}</strong>
                  <small>
                    {time(row.at)} · 操作者 {row.actor}
                    {row.tenant_id != null ? ` · 租户 #${row.tenant_id}` : ""}
                  </small>
                  <small>{row.detail}</small>
                </div>
              </div>
            ))}
          </div>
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
