import { useEffect, useRef, useState } from "react";
import { Check, Copy, RefreshCw } from "lucide-react";
import {
  api,
  type AdminBillingAppeal,
  type AdminBillingOrder,
  type AdminDailyClose,
  type AdminMembershipCode,
  type AdminReferralOverview,
  type AdminUnmatchedTxn,
  type CloudAdminOverview,
  type CloudAdminTenant,
} from "../../api";
import BaseDialog from "../../BaseDialog";
import ConfirmDialog from "../../ConfirmDialog";
import { durationLabel, fmtDate, fmtDateTime, monthsLabel, tierName, tierSub, yuan } from "./membershipModel";
import IncidentAdmin from "./IncidentAdmin";

export type MembershipAdminSection = "membership" | "orders" | "codes" | "referrals" | "incidents";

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
  const [usageTz, setUsageTz] = useState("");

  // 订单与对账
  const [orderQuery, setOrderQuery] = useState("");
  const [orders, setOrders] = useState<AdminBillingOrder[] | null>(null);
  const [unmatched, setUnmatched] = useState<AdminUnmatchedTxn[] | null>(null);
  const [linkTargets, setLinkTargets] = useState<Record<number, string>>({});
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [refundTarget, setRefundTarget] = useState<AdminBillingOrder | null>(null);
  const [appeals, setAppeals] = useState<AdminBillingAppeal[] | null>(null);
  const [closes, setCloses] = useState<AdminDailyClose[] | null>(null);
  // 补开已支付订单（方案 §6.3）：给待认领流水直接开一张已支付订单并结算
  const [reopen, setReopen] = useState<{ row: AdminUnmatchedTxn; email: string; tier: string; months: number } | null>(null);
  const [reopenEmail, setReopenEmail] = useState("");
  const [reopenTier, setReopenTier] = useState("plus");
  const [reopenMonths, setReopenMonths] = useState("1");
  const [reopenNote, setReopenNote] = useState("");

  // 推荐运营（方案 §3.11 / §10）
  const [referrals, setReferrals] = useState<AdminReferralOverview | null>(null);
  const [refLimit, setRefLimit] = useState("");
  const [refDays, setRefDays] = useState("");
  const [refReason, setRefReason] = useState("");
  const [refNote, setRefNote] = useState<Record<number, string>>({});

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
      const [o, u, ap, dc] = await Promise.all([
        api.adminListBillingOrders(query.trim() || undefined),
        api.adminListUnmatched(),
        api.adminListBillingAppeals().catch(() => ({ appeals: [] })),
        api.adminListDailyClose().catch(() => ({ closes: [] })),
      ]);
      if (!alive.current) return;
      setOrders(o.orders ?? []);
      setUnmatched(u.unmatched ?? []);
      setAppeals(ap.appeals ?? []);
      setCloses(dc.closes ?? []);
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  async function approveAppeal(row: AdminBillingAppeal, note: string, orderNo?: string) {
    if (!note.trim()) {
      setNotice({ kind: "error", text: "处理申诉必须填写说明" });
      return;
    }
    await act("approve-appeal-" + row.id, async () => {
      try {
        const r = await api.adminApproveBillingAppeal(row.id, {
          orderNo: orderNo?.trim().toUpperCase() || undefined,
          note: note.trim(),
        });
        setNotice({
          kind: "success",
          text: r.appeal?.refund_no
            ? `申诉 #${row.id} 已通过并登记退款（退款单 ${r.appeal.refund_no}）。`
            : `申诉 #${row.id} 已通过并完成补单。`,
        });
        await loadBilling(orderQuery);
        await onReload();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function rejectAppeal(row: AdminBillingAppeal, note: string) {
    if (!note.trim()) {
      setNotice({ kind: "error", text: "驳回申诉必须填写说明" });
      return;
    }
    await act("reject-appeal-" + row.id, async () => {
      try {
        await api.adminRejectBillingAppeal(row.id, note.trim());
        setNotice({ kind: "success", text: `申诉 #${row.id} 已驳回并通知用户。` });
        await loadBilling(orderQuery);
        await onReload();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function loadCodes() {
    try {
      const data = await api.adminListMembershipCodes();
      if (alive.current) setCodes(data);
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  async function loadReferrals() {
    try {
      const data = await api.adminListReferrals();
      if (!alive.current) return;
      setReferrals(data);
      setRefLimit(String(data.rule.monthly_limit));
      setRefDays(String(data.rule.days));
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  async function saveReferralRule(e: React.FormEvent) {
    e.preventDefault();
    const limit = Math.round(Number(refLimit));
    const days = Math.round(Number(refDays));
    if (!Number.isFinite(limit) || limit < 0 || limit > 50) {
      setNotice({ kind: "error", text: "每月奖励人数上限需在 0–50 之间" });
      return;
    }
    if (!Number.isFinite(days) || days < 1 || days > 30) {
      setNotice({ kind: "error", text: "奖励天数需在 1–30 之间" });
      return;
    }
    await act("referral-rule", async () => {
      try {
        const r = await api.adminSetReferralRule(limit, days);
        setNotice({
          kind: "success",
          text: `推荐规则已更新：每月最多 ${r.rule.monthly_limit} 人、每人 ${r.rule.days} 天（只影响之后新建立的推荐关系）。`,
        });
        await loadReferrals();
      } catch (err) {
        setNotice({ kind: "error", text: String(err) });
      }
    });
  }

  async function revokeReferral(id: number) {
    const note = (refNote[id] ?? "").trim();
    if (!note) {
      setNotice({ kind: "error", text: "撤销推荐奖励必须填写原因" });
      return;
    }
    await act("referral-revoke-" + id, async () => {
      try {
        const r = await api.adminRevokeReferral(id, note);
        setNotice({
          kind: "success",
          text: r.revoked_days > 0
            ? `已撤销推荐关系 #${id} 的奖励，收回未使用的 ${r.revoked_days} 天，并限制邀请人继续参与推荐。`
            : `已撤销推荐关系 #${id} 的奖励记录，并限制邀请人继续参与推荐。`,
        });
        setRefNote((m) => ({ ...m, [id]: "" }));
        await loadReferrals();
      } catch (err) {
        setNotice({ kind: "error", text: String(err) });
      }
    });
  }

  async function flagReferral(tenantId: number, flagged: boolean) {
    const reason = refReason.trim();
    if (flagged && !reason) {
      setNotice({ kind: "error", text: "限制账号参与推荐活动必须填写原因" });
      return;
    }
    await act("referral-flag-" + tenantId, async () => {
      try {
        await api.adminFlagReferral(tenantId, flagged, flagged ? reason : "");
        setNotice({ kind: "success", text: flagged ? "已限制该账号参与推荐活动并通知用户。" : "已解除该账号的推荐参与限制。" });
        setRefReason("");
        await loadReferrals();
      } catch (err) {
        setNotice({ kind: "error", text: String(err) });
      }
    });
  }

  // 首次进入分区或切换分区时加载列表
  useEffect(() => {
    if (section === "orders") void loadBilling(orderQuery);
    if (section === "codes") void loadCodes();
    if (section === "referrals") void loadReferrals();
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

  function openReopen(row: AdminUnmatchedTxn) {
    setReopen({ row, email: "", tier: "plus", months: 1 });
    setReopenEmail("");
    setReopenTier("plus");
    setReopenMonths("1");
    setReopenNote(notes["u" + row.id] ?? "");
  }

  async function submitReopen(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!reopen) return;
    const email = reopenEmail.trim().toLowerCase();
    const note = reopenNote.trim();
    const months = Math.round(Number(reopenMonths) || 0);
    if (!email) {
      setNotice({ kind: "error", text: "请填写要补开的用户邮箱" });
      return;
    }
    if (![1, 3, 6, 12].includes(months)) {
      setNotice({ kind: "error", text: "周期只能是 1 / 3 / 6 / 12 个月" });
      return;
    }
    if (!note) {
      setNotice({ kind: "error", text: "补开订单必须填写原因" });
      return;
    }
    await act("reopen-" + reopen.row.id, async () => {
      try {
        const r = await api.adminReopenUnmatched(reopen.row.id, {
          email,
          tier: reopenTier,
          months,
          note,
        });
        setNotice({
          kind: "success",
          text: `已为 ${email} 补开已支付订单 ${r.order_no}，${tierName(r.tier)} ${monthsLabel(r.months)}，流水分录已关联。`,
        });
        setReopen(null);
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

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">计量时区</p>
                <h2>每日执行额度按统一时区结算</h2>
                <p>各任务仍按自己的时区排期；每日执行次数与重置时间按这里的统一时区核算。改时区只影响下一个计量窗口，不会重置当前窗口已用额度。</p>
              </div>
              <span className="tag">{overview.usage_timezone || "Asia/Shanghai"}</span>
            </div>
            <form
              className="cloud-admin-form"
              onSubmit={(e) => {
                e.preventDefault();
                const tz = (usageTz || overview.usage_timezone || "Asia/Shanghai").trim();
                void act("usage-tz", async () => {
                  const r = await api.adminSetUsageTimezone(tz);
                  setNotice({ kind: "success", text: `计量时区已改为 ${r.timezone}，下一个计量窗口生效。` });
                  setUsageTz("");
                  await onReload();
                });
              }}
            >
              <label>
                IANA 时区名
                <input
                  value={usageTz}
                  onChange={(e) => setUsageTz(e.target.value)}
                  placeholder={overview.usage_timezone || "Asia/Shanghai"}
                />
              </label>
              <button className="btn btn-sm" type="submit" disabled={!!busy}>
                {busy === "usage-tz" ? "保存中…" : "保存计量时区"}
              </button>
            </form>
            <p className="membership-admin-note">当前窗口已用额度不受修改影响；下次重置时间见会员中心「当前额度用量」。</p>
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
                    <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => openReopen(row)}>
                      补开已支付订单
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
                <p className="cloud-admin-eyebrow">用户申诉与退款申请</p>
                <h2>申诉处理</h2>
                <p>用户在订单记录或付款弹窗里提交的「已付款但未到账」「退款申请」。通过退款申请会自动按订单实付登记退款；驳回必须填原因。</p>
              </div>
            </div>
            {appeals === null && <p className="cloud-center-empty">正在读取申诉…</p>}
            {appeals !== null && appeals.length === 0 && <p className="cloud-center-empty">没有待处理的申诉。</p>}
            {(appeals ?? []).map((row) => (
              <div className="cloud-list-row membership-unmatched membership-appeal-row" key={row.id}>
                <div>
                  <strong>
                    #{row.id} · {row.kind === "refund_request" ? "退款申请" : "已付款未到账"} · {row.email}
                  </strong>
                  <small>
                    订单 {row.order_no || "未填写"}
                    {row.trade_no ? ` · 交易号 ${row.trade_no}` : ""}
                    {row.paid_at ? ` · 付款时间 ${row.paid_at}` : ""}
                    {row.reason ? ` · ${row.reason}` : ""}
                    {row.kind === "refund_request" ? (row.eligible ? " · 符合 7 天未使用" : " · 需特批") : ""}
                    {row.status !== "pending" ? ` · 已处理（${row.status}${row.refund_no ? " · " + row.refund_no : ""}）` : ""}
                  </small>
                </div>
                {row.status === "pending" && (
                  <div className="membership-unmatched-actions">
                    {row.kind === "not_credited" && (
                      <input
                        className="membership-inline-input"
                        placeholder="补单的订单号（可空）"
                        aria-label={"申诉 " + row.id + " 订单号"}
                        value={notes["ao" + row.id] ?? ""}
                        onChange={(e) => setNotes((m) => ({ ...m, ["ao" + row.id]: e.target.value.toUpperCase() }))}
                      />
                    )}
                    <input
                      className="membership-inline-input"
                      placeholder="处理说明（必填）"
                      aria-label={"申诉 " + row.id + " 处理说明"}
                      value={notes["a" + row.id] ?? ""}
                      onChange={(e) => setNotes((m) => ({ ...m, ["a" + row.id]: e.target.value }))}
                    />
                    <button
                      className="btn btn-ghost btn-sm"
                      type="button"
                      disabled={!!busy}
                      onClick={() => void approveAppeal(row, notes["a" + row.id] ?? "", notes["ao" + row.id] ?? "")}
                    >
                      {row.kind === "refund_request" ? "通过并退款" : "通过并补单"}
                    </button>
                    <button
                      className="btn btn-ghost btn-sm"
                      type="button"
                      disabled={!!busy}
                      onClick={() => void rejectAppeal(row, notes["a" + row.id] ?? "")}
                    >
                      驳回
                    </button>
                  </div>
                )}
              </div>
            ))}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">独立日终对账</p>
                <h2>每日核对记录</h2>
                <p>每天过零点后核对前一日：漏匹配流水、未关闭订单、已支付未结算订单与待认领流水。有异常会记入审计并在此列出。</p>
              </div>
            </div>
            {closes === null && <p className="cloud-center-empty">正在读取日终对账记录…</p>}
            {closes !== null && closes.length === 0 && <p className="cloud-center-empty">还没有日终对账记录（每天零点后自动生成）。</p>}
            {(closes ?? []).map((c) => (
              <div className="cloud-list-row membership-daily-close" key={c.day}>
                <div>
                  <strong>
                    {c.day} {c.alerts ? <span className="tag tag-warn">有异常</span> : <span className="tag">正常</span>}
                  </strong>
                  <small>
                    查到流水 {c.fetched} 条 · 补匹配 {c.paid} 笔 · 待认领新增 {c.unmatched} 笔
                    {c.alipay_checked ? "" : " · 未调用支付宝查账"}
                    {c.pending_orders > 0 ? ` · 未关闭订单 ${c.pending_orders}` : ""}
                    {c.unsettled_paid > 0 ? ` · 已支付未结算 ${c.unsettled_paid}` : ""}
                    {c.open_unmatched > 0 ? ` · 待认领未处理 ${c.open_unmatched}` : ""}
                  </small>
                  {c.alerts && <small className="membership-daily-close-alert">{c.alerts}</small>}
                </div>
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

      {section === "referrals" && (
        <section id="cloud-admin-referrals" role="tabpanel" aria-label="推荐运营">
          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">老用户推荐奖励</p>
                <h2>推荐运营</h2>
                <p>推荐码绑定、有效注册达成、奖励发放与风控撤销。规则修改只影响之后新建立的推荐关系，已建立的关系保留绑定时锁定的规则。</p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void loadReferrals()}>
                <RefreshCw size={14} aria-hidden="true" />刷新
              </button>
            </div>
            {!referrals && <p className="cloud-center-empty">正在读取推荐数据…</p>}
            {referrals && (
              <>
                <div className="cloud-admin-kpis">
                  <article><strong>{referrals.stats.total}</strong><span>推荐关系</span></article>
                  <article><strong>{referrals.stats.pending}</strong><span>待达成</span></article>
                  <article><strong>{referrals.stats.achieved}</strong><span>已达成</span></article>
                  <article><strong>{referrals.stats.granted}</strong><span>已发奖励</span></article>
                  <article><strong>{referrals.stats.limit_reached}</strong><span>月上限未发</span></article>
                  <article><strong>{referrals.stats.blocked}</strong><span>风控拦截</span></article>
                  <article><strong>{referrals.stats.revoked}</strong><span>已撤销</span></article>
                  <article><strong>{referrals.stats.total_reward_days}<small> 天</small></strong><span>累计奖励时长</span></article>
                </div>
                <form className="cloud-admin-form" onSubmit={(e) => void saveReferralRule(e)} aria-label="推荐规则">
                  <label>
                    每月奖励人数上限
                    <input value={refLimit} onChange={(e) => setRefLimit(e.target.value)} inputMode="numeric" aria-label="推荐每月上限" />
                  </label>
                  <label>
                    每人奖励天数
                    <input value={refDays} onChange={(e) => setRefDays(e.target.value)} inputMode="numeric" aria-label="推荐奖励天数" />
                  </label>
                  <button className="btn btn-sm" type="submit" disabled={!!busy}>
                    {busy === "referral-rule" ? "保存中…" : "保存推荐规则"}
                  </button>
                </form>
                <p className="membership-admin-note">
                  当前规则：每月最多 {referrals.rule.monthly_limit} 人、每人 {referrals.rule.days} 天 {referrals.rule.tier_name}；
                  达成条件：{referrals.rule.condition ?? "新用户完成注册后，首次成功绑定设备或完成一次云端任务"}。
                  同一邀请人名下 24 小时内同注册 IP 达到 {referrals.rule.same_ip_hint_count ?? 3} 条会标记「需复核」，不单独作为作弊判定。
                </p>
                <label className="cloud-admin-search">
                  <span>限制原因（限制账号或重设风控时必填）</span>
                  <input value={refReason} onChange={(e) => setRefReason(e.target.value)} placeholder="如 批量虚假推荐" aria-label="推荐风控原因" />
                </label>
              </>
            )}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">风控名单</p>
                <h2>被限制参与的账号</h2>
                <p>撤销奖励或手工限制后进入本名单；被限制账号不能生成新推荐码，待达成关系达成时直接拦截，可在客户端提交申诉由这里复核解除。</p>
              </div>
            </div>
            {referrals && referrals.flags.length === 0 && <p className="cloud-center-empty">没有被限制参与的账号。</p>}
            {(referrals?.flags ?? []).map((f) => (
              <div className="cloud-list-row membership-referral-flag" key={f.tenant_id}>
                <div>
                  <strong>{f.email || `账号 #${f.tenant_id}`}</strong>
                  <small>
                    原因：{f.reason || "—"} · 操作人 {f.operator || "—"} · {fmtDateTime(f.updated_at)}
                    {f.appealed_at > 0 ? ` · 已申诉（${fmtDateTime(f.appealed_at)}）：${f.appeal_note}` : ""}
                  </small>
                </div>
                <div className="membership-unmatched-actions">
                  <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void flagReferral(f.tenant_id, false)}>
                    解除限制
                  </button>
                </div>
              </div>
            ))}
          </div>

          <div className="panel cloud-list cloud-admin-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">推荐关系</p>
                <h2>最近推荐记录</h2>
                <p>邀请人、被邀请人、达成方式、奖励状态与风控状态。撤销奖励需填写原因，未使用的部分会收回并保留流水记录。</p>
              </div>
            </div>
            {referrals && referrals.relations.length === 0 && <p className="cloud-center-empty">还没有推荐关系。</p>}
            {(referrals?.relations ?? []).map((r) => (
              <div className="cloud-list-row membership-referral-row" key={r.id}>
                <div>
                  <strong>
                    #{r.id} · {r.inviter} → {r.invitee}
                    {r.signup_ip_hint ? <span className="tag tag-warn">同 IP 需复核（{r.same_ip_count}）</span> : null}
                  </strong>
                  <small>
                    {r.status === "pending" ? "待达成" : r.status === "achieved" ? "已达成" : "已拒绝"}
                    {r.achievement_by ? `（${r.achievement_by === "device" ? "首次绑定设备" : "完成云端任务"}）` : ""}
                    {r.achieved_at ? ` · ${fmtDateTime(r.achieved_at)}` : ""}
                    {" · "}奖励 {r.reward_days} 天 {tierName(r.reward_tier)}（月上限 {r.monthly_limit} 人）
                    {" · "}
                    {r.reward_status === "granted"
                      ? `已发放（${r.reward_start_at ? fmtDate(r.reward_start_at) : "?"} 至 ${r.reward_end_at ? fmtDate(r.reward_end_at) : "?"}）`
                      : r.reward_status === "limit_reached"
                        ? "本月上限未发放"
                        : r.reward_status === "blocked"
                          ? "风控拦截未发放"
                          : r.reward_status === "revoked"
                            ? "已撤销"
                            : "未发放"}
                    {r.risk_status !== "clean" ? ` · 风控：${r.risk_status === "revoked" ? "已撤销并限制参与" : "拦截"}（${r.risk_reason}）` : ""}
                  </small>
                  {r.reward_status === "granted" && r.risk_status === "clean" && (
                    <div className="membership-unmatched-actions">
                      <input
                        className="membership-inline-input"
                        placeholder="撤销原因（必填）"
                        aria-label={"撤销推荐 " + r.id + " 原因"}
                        value={refNote[r.id] ?? ""}
                        onChange={(e) => setRefNote((m) => ({ ...m, [r.id]: e.target.value }))}
                      />
                      <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void revokeReferral(r.id)}>
                        撤销奖励
                      </button>
                    </div>
                  )}
                  <div className="membership-unmatched-actions">
                    <button
                      className="btn btn-ghost btn-sm"
                      type="button"
                      disabled={!!busy}
                      onClick={() => void flagReferral(r.inviter_id, true)}
                    >
                      限制邀请人
                    </button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      {section === "incidents" && <IncidentAdmin overview={overview} onNotice={setNotice} />}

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
      {reopen && (
        <BaseDialog className="location-dialog confirm-dialog" aria-label="补开已支付订单" onDismiss={() => setReopen(null)} blocked={!!busy}>
          <div className="panel cloud-login-card">
          <h2>补开已支付订单</h2>
          <form className="cloud-admin-form" onSubmit={(e) => void submitReopen(e)}>
            <p className="membership-admin-note">
              流水金额 {yuan(reopen.row.amount_cents)}（{reopen.row.trans_dt}，交易号 {reopen.row.trade_no}）。
              按所选用户、套餐与周期补开一张与流水金额一致的已支付订单，并走与自动匹配相同的权益结算。
            </p>
            <label>
              用户邮箱
              <input value={reopenEmail} onChange={(e) => setReopenEmail(e.target.value)} placeholder="user@example.com" aria-label="补开订单用户邮箱" />
            </label>
            <label>
              套餐
              <select value={reopenTier} onChange={(e) => setReopenTier(e.target.value)} aria-label="补开订单套餐">
                {PAID_TIERS.map((t) => (
                  <option key={t} value={t}>{tierName(t)}（{tierSub(t)}）</option>
                ))}
              </select>
            </label>
            <label>
              周期
              <select value={reopenMonths} onChange={(e) => setReopenMonths(e.target.value)} aria-label="补开订单周期">
                {[1, 3, 6, 12].map((m) => (
                  <option key={m} value={String(m)}>{monthsLabel(m)}</option>
                ))}
              </select>
            </label>
            <label>
              原因（必填）
              <input value={reopenNote} onChange={(e) => setReopenNote(e.target.value)} placeholder="如 用户付款时订单已过期，金额一致" aria-label="补开订单原因" />
            </label>
            <div className="dialog-actions">
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => setReopen(null)}>取消</button>
              <button className="btn btn-primary btn-sm" type="submit" disabled={!!busy}>确认补开</button>
            </div>
          </form>
          </div>
        </BaseDialog>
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
