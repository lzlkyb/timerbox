import { useEffect, useRef, useState } from "react";
import { Check, Copy, RefreshCw } from "lucide-react";
import {
  api,
  type AdminBillingOrder,
  type AdminMembershipCode,
  type AdminUnmatchedTxn,
  type CloudAdminOverview,
  type CloudAdminTenant,
} from "../../api";
import BaseDialog from "../../BaseDialog";
import ConfirmDialog from "../../ConfirmDialog";
import { durationLabel, fmtDate, fmtDateTime, monthsLabel, tierName, tierSub, yuan } from "./membershipModel";

export type MembershipAdminSection = "membership" | "orders" | "codes";

type Notice = { kind: "success" | "error"; text: string };

const PAID_TIERS = ["starter", "plus", "pro", "max"];

interface Props {
  section: MembershipAdminSection;
  overview: CloudAdminOverview;
  onReload: () => Promise<void>;
}

function TierBadge({ tier }: { tier: string }) {
  return (
    <span className="tag">
      {tierName(tier)}
      {tierSub(tier) && tier !== "free" ? ` · ${tierSub(tier)}` : ""}
    </span>
  );
}

function centsInput(cents: number): string {
  return (cents / 100).toFixed(2);
}

/** 会员运营三个分区：会员管理与赠送、订单与对账、兑换码与赠送。 */
export default function MembershipAdmin({ section, overview, onReload }: Props) {
  const [notice, setNotice] = useState<Notice | null>(null);
  const [busy, setBusy] = useState("");
  const [memberQuery, setMemberQuery] = useState("");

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

  // 批量赠送 / 首发赠送 / 开关
  const [batchKey, setBatchKey] = useState("compensation_2026");
  const [grantTier, setGrantTier] = useState("starter");
  const [grantMonths, setGrantMonths] = useState("1");
  const [grantIds, setGrantIds] = useState("");
  const [grantReason, setGrantReason] = useState("");
  const [launchPreview, setLaunchPreview] = useState<{
    cutoff: number;
    eligible: number[];
    already_granted: number;
    granted: number;
    skipped: number;
    dry_run: boolean;
  } | null>(null);
  const [confirmLaunch, setConfirmLaunch] = useState(false);
  const [confirmSwitch, setConfirmSwitch] = useState<boolean | null>(null);

  // 订单与对账
  const [orderQuery, setOrderQuery] = useState("");
  const [orders, setOrders] = useState<AdminBillingOrder[] | null>(null);
  const [unmatched, setUnmatched] = useState<AdminUnmatchedTxn[] | null>(null);
  const [linkTargets, setLinkTargets] = useState<Record<number, string>>({});
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [refundTarget, setRefundTarget] = useState<AdminBillingOrder | null>(null);

  // 兑换码
  const [codeTier, setCodeTier] = useState("plus");
  const [codeMonths, setCodeMonths] = useState("1");
  const [codeCount, setCodeCount] = useState("5");
  const [codeExpires, setCodeExpires] = useState("");
  const [codeNote, setCodeNote] = useState("");
  const [generated, setGenerated] = useState<string[]>([]);
  const [copiedAll, setCopiedAll] = useState(false);
  const [codes, setCodes] = useState<{ codes: AdminMembershipCode[]; summary: { unused: number; used: number; disabled: number } } | null>(null);

  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => setNotice(null), [section]);

  async function loadBilling(query: string) {
    try {
      const [o, u] = await Promise.all([
        api.adminListBillingOrders(query.trim() || undefined),
        api.adminListUnmatched(),
      ]);
      if (!alive.current) return;
      setOrders(o.orders ?? []);
      setUnmatched(u.unmatched ?? []);
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  async function loadCodes() {
    try {
      const data = await api.adminListMembershipCodes();
      if (alive.current) setCodes(data);
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  // 首次进入分区或切换分区时加载列表
  useEffect(() => {
    if (section === "orders") void loadBilling(orderQuery);
    if (section === "codes") void loadCodes();
    // 只在进入分区时执行一次；搜索由按钮触发
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [section]);

  const members = overview.tenants.filter((t) =>
    (t.email + " " + t.id + " " + tierName(t.tier ?? t.plan ?? "free") + " " + (t.is_admin ? "管理员" : "用户"))
      .toLowerCase()
      .includes(memberQuery.trim().toLowerCase()),
  );
  const launch = overview.launch_gift;
  const enabled = overview.membership_enabled === true;
  const business = overview.business;

  async function previewLaunch() {
    await act("launch-preview", async () => {
      const r = await api.adminRunLaunchGift(true);
      setLaunchPreview(r);
      setNotice({
        kind: "success",
        text: `符合条件 ${r.eligible.length} 人；此前已发放 ${r.already_granted} 人。确认后按名单发放 1 个月 Plus。`,
      });
    });
  }

  async function runLaunch() {
    setConfirmLaunch(false);
    await act("launch-run", async () => {
      const r = await api.adminRunLaunchGift(false);
      setLaunchPreview(r);
      setNotice({ kind: "success", text: `首发赠送已执行：本次发放 ${r.granted} 人，跳过 ${r.skipped} 人。` });
      await onReload();
    });
  }

  async function toggleMembership(next: boolean) {
    setConfirmSwitch(null);
    await act("membership-switch", async () => {
      await api.adminSetMembershipEnabled(next);
      setNotice({
        kind: "success",
        text: next
          ? "会员开关已开启：Free 按 1 个云端任务 / 3 个账号 / 每日 30 次执行。"
          : "会员开关已关闭：Free 沿用旧额度（10 任务 / 5 凭据 / 30 次）。",
      });
      await onReload();
    });
  }

  async function submitGrant(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const ids = grantIds
      .split(/[\s,，、]+/)
      .map((v) => v.trim())
      .filter(Boolean)
      .map(Number);
    if (ids.length === 0 || ids.some((n) => !Number.isInteger(n) || n <= 0)) {
      setNotice({ kind: "error", text: "请填写要发放的用户编号（多个用逗号分隔）" });
      return;
    }
    if (!batchKey.trim() || !grantReason.trim()) {
      setNotice({ kind: "error", text: "批次标识和发放原因都必须填写" });
      return;
    }
    const months = Math.max(0, Math.round(Number(grantMonths) || 0));
    if (months <= 0) {
      setNotice({ kind: "error", text: "时长至少 1 个月" });
      return;
    }
    await act("grant", async () => {
      const r = await api.adminGrantMembershipBatch({
        batchKey: batchKey.trim(),
        tier: grantTier,
        months,
        days: 0,
        tenantIds: ids,
        reason: grantReason.trim(),
      });
      setNotice({ kind: "success", text: `已发放 ${r.granted} 人，跳过 ${r.skipped} 人（同批次已发过）。` });
      setGrantIds("");
      await onReload();
    });
  }

  async function linkUnmatched(row: AdminUnmatchedTxn) {
    const orderNo = (linkTargets[row.id] ?? "").trim().toUpperCase();
    const note = (notes["u" + row.id] ?? "").trim();
    if (!orderNo) {
      setNotice({ kind: "error", text: "请填写关联的订单号" });
      return;
    }
    if (!note) {
      setNotice({ kind: "error", text: "人工关联必须填写原因" });
      return;
    }
    await act("link-" + row.id, async () => {
      try {
        await api.adminLinkUnmatched(row.id, orderNo, note);
        setNotice({ kind: "success", text: `流水 ${row.trade_no} 已关联到订单 ${orderNo}。` });
        setLinkTargets((m) => ({ ...m, [row.id]: "" }));
        setNotes((m) => ({ ...m, ["u" + row.id]: "" }));
        await loadBilling(orderQuery);
        await onReload();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function ignoreUnmatched(row: AdminUnmatchedTxn) {
    const note = (notes["u" + row.id] ?? "").trim();
    if (!note) {
      setNotice({ kind: "error", text: "忽略流水必须填写原因" });
      return;
    }
    await act("ignore-" + row.id, async () => {
      try {
        await api.adminIgnoreUnmatched(row.id, note);
        setNotice({ kind: "success", text: `流水 ${row.trade_no} 已忽略并记录原因。` });
        setNotes((m) => ({ ...m, ["u" + row.id]: "" }));
        await loadBilling(orderQuery);
        await onReload();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function createCodes(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const months = Math.max(0, Math.round(Number(codeMonths) || 0));
    const count = Math.max(1, Math.min(500, Math.round(Number(codeCount) || 1)));
    if (months <= 0) {
      setNotice({ kind: "error", text: "时长至少 1 个月" });
      return;
    }
    let expiresAt = 0;
    if (codeExpires.trim()) {
      const t = Math.floor(new Date(codeExpires + "T23:59:59").getTime() / 1000);
      if (!Number.isFinite(t) || t <= Date.now() / 1000) {
        setNotice({ kind: "error", text: "兑换截止日期必须晚于现在" });
        return;
      }
      expiresAt = t;
    }
    await act("create-codes", async () => {
      try {
        const r = await api.adminCreateMembershipCodes({
          tier: codeTier,
          months,
          days: 0,
          count,
          expiresAt,
          note: codeNote.trim(),
        });
        setGenerated(r.codes ?? []);
        setCopiedAll(false);
        setNotice({ kind: "success", text: `已生成 ${(r.codes ?? []).length} 个兑换码，原码只显示这一次。` });
        await loadCodes();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function disableCode(code: AdminMembershipCode) {
    await act("disable-" + code.id, async () => {
      try {
        const r = await api.adminDisableMembershipCode(code.id);
        setNotice({
          kind: r.disabled > 0 ? "success" : "error",
          text: r.disabled > 0 ? `已停用兑换码 ${code.id}` : "兑换码不存在或已不是未使用状态",
        });
        await loadCodes();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function copyGenerated() {
    if (generated.length === 0) return;
    try {
      if (!navigator.clipboard?.writeText) {
        setNotice({ kind: "error", text: "当前环境不支持自动复制，请手动选中兑换码复制。" });
        return;
      }
      await navigator.clipboard.writeText(generated.join("\n"));
      setCopiedAll(true);
    } catch {
      setNotice({ kind: "error", text: "复制失败，请手动选中兑换码复制。" });
    }
  }

  return (
    <div className="cloud-admin-section" data-section={section}>
      {notice && (
        <p className={"cloud-msg cloud-msg-" + notice.kind} role={notice.kind === "error" ? "alert" : "status"}>
          {notice.text}
        </p>
      )}

      {section === "membership" && (
        <section id="cloud-admin-membership" role="tabpanel" aria-label="会员管理">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">会员权益</p>
                <h2>会员管理</h2>
                <p>查看套餐、状态、到期时间；手工赠送必须填原因并记审计。</p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void onReload()} disabled={!!busy}>
                <RefreshCw size={14} aria-hidden="true" />刷新管理
              </button>
            </div>
            {business && (
              <div className="membership-admin-kpis" style={{ padding: "0 17px 12px" }}>
                <div><span>有效付费会员</span><strong>{business.active_paid}</strong></div>
                <div><span>历史档用户</span><strong>{business.legacy}</strong></div>
                <div><span>到期用户（7 天）</span><strong>{business.expiring_7d}</strong></div>
                <div><span>待认领流水</span><strong>{business.unmatched_pending}</strong></div>
              </div>
            )}
            <div className="cloud-admin-list-tools">
              <label className="cloud-admin-search">
                <span>搜索会员</span>
                <input
                  type="search"
                  value={memberQuery}
                  onChange={(e) => setMemberQuery(e.target.value)}
                  placeholder="邮箱、编号、套餐或角色"
                  aria-label="搜索会员"
                />
              </label>
              <span className="cloud-admin-count">{members.length} / {overview.tenants.length} 个用户</span>
            </div>
            {overview.tenants.length === 0 && <p className="cloud-center-empty">还没有租户。</p>}
            {overview.tenants.length > 0 && members.length === 0 && <p className="cloud-center-empty">没有匹配的会员。</p>}
            {members.map((tenant: CloudAdminTenant) => {
              const tier = tenant.tier ?? tenant.plan ?? "free";
              return (
                <div className="cloud-list-row" key={tenant.id}>
                  <div>
                    <strong>{tenant.email}</strong>
                    <small>
                      #{tenant.id} · {tenant.is_admin ? "管理员（不参与自动赠送）" : "用户"}
                      {tenant.current_period_end
                        ? ` · 到期 ${fmtDate(tenant.current_period_end)}`
                        : tier === "legacy_pro" || tier === "legacy_invite"
                          ? " · 历史权益有效"
                          : " · 无到期时间"}
                    </small>
                  </div>
                  <TierBadge tier={tier} />
                </div>
              );
            })}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">批量赠送</p>
                <h2>发放批次</h2>
                <p>按批次标识幂等：同一批、同一租户只会发放一次；重跑不会重复增加时长。</p>
              </div>
            </div>
            <form className="cloud-admin-form" onSubmit={(e) => void submitGrant(e)}>
              <label>
                批次标识
                <input value={batchKey} onChange={(e) => setBatchKey(e.target.value)} placeholder="compensation_2026" required />
              </label>
              <label>
                套餐
                <select value={grantTier} onChange={(e) => setGrantTier(e.target.value)}>
                  {PAID_TIERS.map((t) => (
                    <option key={t} value={t}>{tierName(t)}（{tierSub(t)}）</option>
                  ))}
                </select>
              </label>
              <label>
                时长（月）
                <input type="number" min={1} max={12} value={grantMonths} onChange={(e) => setGrantMonths(e.target.value)} />
              </label>
              <label>
                用户编号（逗号分隔）
                <input value={grantIds} onChange={(e) => setGrantIds(e.target.value)} placeholder="如 2,3,4" required />
              </label>
              <label>
                发放原因
                <input value={grantReason} onChange={(e) => setGrantReason(e.target.value)} placeholder="如 故障补偿 3 天" required />
              </label>
              <button className="btn btn-primary btn-sm" type="submit" disabled={!!busy}>
                {busy === "grant" ? "发放中…" : "发放"}
              </button>
            </form>
            <p className="membership-admin-note">赠送写入订阅（来源 grant），并从当前有效期顺延；管理员、已封禁账号不参与自动批次。</p>
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">首发赠送</p>
                <h2>老用户过渡：1 个月 Plus</h2>
                <p>老用户 = 活动生效时间之前注册的普通正常账号；测试邮箱、管理员排除。先预览名单，确认后执行，按批次 {launch?.batch_key ?? "launch_gift_2026"} 幂等。</p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void previewLaunch()} disabled={!!busy}>
                {busy === "launch-preview" ? "读取中…" : "预览名单"}
              </button>
            </div>
            <p className="cloud-admin-hint">
              {launch && launch.granted > 0
                ? `已发放 ${launch.granted} 人，失败 ${launch.failed} 人${launch.last_at ? `，最近 ${fmtDateTime(launch.last_at)}` : ""}。`
                : "该批次还没有执行过。"}
              {launch?.cutoff ? ` 活动生效时间 ${fmtDateTime(launch.cutoff)}。` : " 首次执行时固定活动生效时间。"}
            </p>
            {launchPreview && (
              <div className="membership-codes-box" role="status">
                <strong>
                  {launchPreview.dry_run ? "预览结果（未发放）" : "执行结果"}：符合条件 {launchPreview.eligible.length} 人
                  {!launchPreview.dry_run ? `，本次发放 ${launchPreview.granted} 人` : ""}
                </strong>
                <p className="hint">
                  活动生效时间 {fmtDateTime(launchPreview.cutoff)}；此前已发放 {launchPreview.already_granted} 人。
                  {launchPreview.eligible.length > 0 ? ` 名单编号：${launchPreview.eligible.join("、")}` : " 没有新的符合条件用户。"}
                </p>
                {launchPreview.dry_run && launchPreview.eligible.length > 0 && (
                  <button className="btn btn-primary btn-sm" type="button" onClick={() => setConfirmLaunch(true)}>
                    确认发放 1 个月 Plus
                  </button>
                )}
              </div>
            )}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">会员开关</p>
                <h2>灰度与开关</h2>
                <p>会员功能默认关闭；关闭时 Free 沿用旧额度（10 任务 / 5 凭据），打开后 Free 变为 1 任务 / 3 账号 / 30 次每日执行。</p>
              </div>
              <span className={"tag" + (enabled ? " tag-online" : "")}>{enabled ? "已开启" : "关闭（默认）"}</span>
            </div>
            <div className="cloud-admin-form">
              <button className="btn btn-sm" type="button" onClick={() => setConfirmSwitch(!enabled)}>
                {enabled ? "关闭会员开关" : "开启会员开关"}
              </button>
            </div>
            <p className="membership-admin-note">
              新注册用户注册赠 1 个月 Starter 仅在开关打开时生效；关闭时不会发放。
            </p>
          </div>
        </section>
      )}

      {section === "orders" && (
        <section id="cloud-admin-orders" role="tabpanel" aria-label="订单与对账">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">支付与对账</p>
                <h2>待认领流水</h2>
                <p>未匹配到订单的入账流水。关联到订单必须填原因，金额必须与订单应付完全一致。</p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void loadBilling(orderQuery)}>
                <RefreshCw size={14} aria-hidden="true" />刷新
              </button>
            </div>
            {unmatched === null && <p className="cloud-center-empty">正在读取待认领流水…</p>}
            {unmatched !== null && unmatched.length === 0 && <p className="cloud-center-empty">待认领流水已清空。</p>}
            {(unmatched ?? []).map((row) => (
              <div className="cloud-list-row membership-unmatched" key={row.id}>
                <div>
                  <strong>{yuan(row.amount_cents)} · {row.reason}</strong>
                  <small>
                    {row.trans_dt} · 流水 {row.trade_no} · 付款方 {row.other_account || "未知"}
                    {row.status !== "pending" ? ` · 已处理（${row.status}${row.linked_order_no ? " → " + row.linked_order_no : ""}）` : ""}
                  </small>
                </div>
                {row.status === "pending" && (
                  <div className="membership-unmatched-actions">
                    <input
                      className="membership-inline-input"
                      placeholder="关联的订单号"
                      aria-label={"流水 " + row.trade_no + " 关联订单号"}
                      value={linkTargets[row.id] ?? ""}
                      onChange={(e) => setLinkTargets((m) => ({ ...m, [row.id]: e.target.value.toUpperCase() }))}
                    />
                    <input
                      className="membership-inline-input"
                      placeholder="关联/忽略原因"
                      aria-label={"流水 " + row.trade_no + " 处理原因"}
                      value={notes["u" + row.id] ?? ""}
                      onChange={(e) => setNotes((m) => ({ ...m, ["u" + row.id]: e.target.value }))}
                    />
                    <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void linkUnmatched(row)}>
                      关联订单
                    </button>
                    <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void ignoreUnmatched(row)}>
                      忽略
                    </button>
                  </div>
                )}
              </div>
            ))}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">订单</p>
                <h2>最近订单</h2>
                <p>搜索订单、查看渠道交易号与状态；已支付订单可登记人工退款（首版无 API 原路退款）。</p>
              </div>
            </div>
            <div className="cloud-admin-list-tools">
              <label className="cloud-admin-search">
                <span>搜索订单</span>
                <input
                  type="search"
                  value={orderQuery}
                  onChange={(e) => setOrderQuery(e.target.value)}
                  placeholder="订单号、邮箱或状态"
                  aria-label="搜索订单"
                />
              </label>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void loadBilling(orderQuery)}>
                搜索
              </button>
            </div>
            {orders === null && <p className="cloud-center-empty">正在读取订单…</p>}
            {orders !== null && orders.length === 0 && (
              <p className="cloud-center-empty">还没有订单。用户下单后会出现在这里，并在云端中心订单记录里同步展示。</p>
            )}
            {orders !== null && orders.length > 0 && (
              <div className="membership-table-wrap">
                <table className="membership-table">
                  <thead>
                    <tr><th>订单号</th><th>用户</th><th>套餐</th><th>实付</th><th>状态</th><th /></tr>
                  </thead>
                  <tbody>
                    {orders.map((o) => (
                      <tr key={o.order_no}>
                        <td><code>{o.order_no}</code></td>
                        <td>{o.email}</td>
                        <td>{o.tier_name} · {monthsLabel(o.months)}</td>
                        <td>{yuan(o.pay_cents)}{o.price_kind === "first" ? <span className="tag tag-warn">首购</span> : null}</td>
                        <td>
                          <span className={"secondary-badge " + (o.status === "paid" ? "ok" : o.status === "pending" ? "warn" : "")}>
                            {o.status === "paid" ? "已支付" : o.status === "pending" ? "待支付" : o.status === "cancelled" ? "已关闭" : o.status === "expired" ? "已过期" : o.status === "refunded" ? "已退款" : o.status}
                          </span>
                        </td>
                        <td>
                          <button
                            className="btn btn-ghost btn-sm"
                            type="button"
                            disabled={o.status !== "paid"}
                            onClick={() => setRefundTarget(o)}
                          >
                            登记退款
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </section>
      )}

      {section === "codes" && (
        <section id="cloud-admin-codes" role="tabpanel" aria-label="兑换码与赠送">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">兑换码</p>
                <h2>生成兑换码</h2>
                <p>按套餐和时长批量生成；原码只在生成时显示一次，之后只保留摘要。停用只影响未兑换的码。</p>
              </div>
            </div>
            <form className="cloud-admin-form" onSubmit={(e) => void createCodes(e)}>
              <label>
                套餐
                <select value={codeTier} onChange={(e) => setCodeTier(e.target.value)}>
                  {PAID_TIERS.map((t) => (
                    <option key={t} value={t}>{tierName(t)}（{tierSub(t)}）</option>
                  ))}
                </select>
              </label>
              <label>
                时长（月）
                <input type="number" min={1} max={12} value={codeMonths} onChange={(e) => setCodeMonths(e.target.value)} />
              </label>
              <label>
                数量
                <input type="number" min={1} max={500} value={codeCount} onChange={(e) => setCodeCount(e.target.value)} />
              </label>
              <label>
                兑换截止日期（可空）
                <input type="date" value={codeExpires} onChange={(e) => setCodeExpires(e.target.value)} />
              </label>
              <label>
                备注（可空）
                <input value={codeNote} onChange={(e) => setCodeNote(e.target.value)} placeholder="如 双十二活动" />
              </label>
              <button className="btn btn-primary btn-sm" type="submit" disabled={!!busy}>
                {busy === "create-codes" ? "生成中…" : "生成"}
              </button>
            </form>
            {generated.length > 0 && (
              <div className="membership-codes-box" role="status">
                <strong>刚生成的兑换码（只显示这一次）</strong>
                <div className="membership-code-grid">
                  {generated.map((c) => <code key={c}>{c}</code>)}
                </div>
                <p className="hint">请现在复制分发给用户。刷新后无法再次查看原码。</p>
                <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copyGenerated()}>
                  {copiedAll ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                  {copiedAll ? "已复制全部" : "复制全部"}
                </button>
              </div>
            )}
            <p className="membership-admin-note">用户侧入口在「云端中心 → 会员卡 → 兑换会员码」，先预览再确认；同一用户经兑换码累计获得时长不超过 365 天。</p>
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">已生成</p>
                <h2>兑换码列表</h2>
                <p>
                  {codes
                    ? `未使用 ${codes.summary.unused} · 已使用 ${codes.summary.used} · 已停用 ${codes.summary.disabled}`
                    : "正在读取兑换码…"}
                </p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void loadCodes()}>
                <RefreshCw size={14} aria-hidden="true" />刷新
              </button>
            </div>
            {codes && codes.codes.length === 0 && <p className="cloud-center-empty">还没有生成过兑换码。</p>}
            {codes && codes.codes.length > 0 && (
              <div className="membership-table-wrap">
                <table className="membership-table">
                  <thead>
                    <tr><th>摘要</th><th>套餐</th><th>时长</th><th>状态</th><th>截止</th><th>备注</th><th /></tr>
                  </thead>
                  <tbody>
                    {codes.codes.map((c) => (
                      <tr key={c.id}>
                        <td><code>{c.id}</code></td>
                        <td>{tierName(c.tier)}</td>
                        <td>{durationLabel(c.months, c.days)}</td>
                        <td>
                          <span className={"secondary-badge " + (c.status === "used" ? "ok" : c.status === "unused" ? "warn" : "")}>
                            {c.status === "used" ? "已使用" : c.status === "unused" ? "未使用" : c.status === "disabled" ? "已停用" : c.status}
                          </span>
                        </td>
                        <td>{c.expires_at > 0 ? fmtDate(c.expires_at) : "长期"}</td>
                        <td>{c.note || "—"}</td>
                        <td>
                          {c.status === "unused" && (
                            <button
                              className="btn btn-ghost btn-sm"
                              type="button"
                              disabled={!!busy}
                              onClick={() => void disableCode(c)}
                            >
                              停用
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </section>
      )}

      {confirmLaunch && (
        <ConfirmDialog
          title="发放老用户首发赠送？"
          confirmLabel="确认发放"
          onCancel={() => setConfirmLaunch(false)}
          onConfirm={() => void runLaunch()}
        >
          <p>
            将给 {launchPreview?.eligible.length ?? 0} 位老用户各发放 1 个月 Plus；活动生效时间会固定为
            {launchPreview ? fmtDateTime(launchPreview.cutoff) : "本次时间"}，重跑同一批次不会重复加时长。
          </p>
        </ConfirmDialog>
      )}
      {confirmSwitch !== null && (
        <ConfirmDialog
          title={confirmSwitch ? "开启会员开关？" : "关闭会员开关？"}
          confirmLabel={confirmSwitch ? "确认开启" : "确认关闭"}
          onCancel={() => setConfirmSwitch(null)}
          onConfirm={() => void toggleMembership(confirmSwitch)}
        >
          <p>
            {confirmSwitch
              ? "开启后 Free 的额度从 10 个云端任务 / 5 条凭据 / 30 次执行变为 1 个云端任务 / 3 个账号 / 每日 30 次；新注册用户会获赠 1 个月 Starter。"
              : "关闭后 Free 沿用旧额度（10 任务 / 5 凭据 / 30 次），新注册用户不再自动赠送 Starter；已有付费订阅不受影响。"}
          </p>
        </ConfirmDialog>
      )}
      {refundTarget && (
        <RefundDialog
          order={refundTarget}
          onClose={() => setRefundTarget(null)}
          onDone={async (text) => {
            setRefundTarget(null);
            setNotice({ kind: "success", text });
            await loadBilling(orderQuery);
          }}
          onError={(text) => setNotice({ kind: "error", text })}
        />
      )}
    </div>
  );
}

function RefundDialog({
  order,
  onClose,
  onDone,
  onError,
}: {
  order: AdminBillingOrder;
  onClose: () => void;
  onDone: (text: string) => void | Promise<void>;
  onError: (text: string) => void;
}) {
  const [amount, setAmount] = useState(() => centsInput(order.pay_cents));
  const [channelNo, setChannelNo] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const yuanValue = Number(amount);
    if (!Number.isFinite(yuanValue) || yuanValue <= 0) {
      onError("退款金额必须大于 0");
      return;
    }
    const cents = Math.round(yuanValue * 100);
    if (cents > order.pay_cents) {
      onError(`退款金额不能超过实付金额（${yuan(order.pay_cents)}）`);
      return;
    }
    if (!note.trim()) {
      onError("退款必须填写原因");
      return;
    }
    setBusy(true);
    try {
      const r = await api.adminRecordRefund(order.order_no, cents, channelNo.trim(), note.trim());
      await onDone(`已登记退款 ${yuan(cents)}（退款单号 ${r.refund_no}），并通知用户。`);
    } catch (err) {
      onError(String(err));
      setBusy(false);
    }
  }

  return (
    <BaseDialog className="location-dialog confirm-dialog" aria-label="登记退款" onDismiss={onClose} blocked={busy}>
      <div className="panel cloud-login-card">
        <h2>登记退款</h2>
        <p>
          订单 {order.order_no} · {order.email} · {order.tier_name} {monthsLabel(order.months)} · 实付 {yuan(order.pay_cents)}。
          首版没有 API 原路退款，这里只记录退款结果；请先在支付宝完成退款。退款不恢复首购资格。
        </p>
        <form onSubmit={(e) => void submit(e)}>
          <label className="cloud-login-field">
            <span>退款金额（元）</span>
            <input value={amount} onChange={(e) => setAmount(e.target.value)} inputMode="decimal" required />
          </label>
          <label className="cloud-login-field">
            <span>渠道退款单号（可空）</span>
            <input value={channelNo} onChange={(e) => setChannelNo(e.target.value)} placeholder="支付宝退款流水号" />
          </label>
          <label className="cloud-login-field">
            <span>退款原因</span>
            <input value={note} onChange={(e) => setNote(e.target.value)} placeholder="如 7 天内未使用申请退款" required />
          </label>
          <div className="cloud-access-actions">
            <button className="btn btn-ghost" type="button" onClick={onClose} disabled={busy}>取消</button>
            <button className="btn btn-danger" type="submit" disabled={busy}>{busy ? "登记中…" : "确认登记退款"}</button>
          </div>
        </form>
      </div>
    </BaseDialog>
  );
}
