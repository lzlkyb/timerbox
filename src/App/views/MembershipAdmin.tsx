import TrialAdmin from "./TrialAdmin";
import { useEffect, useRef, useState } from "react";
import { Check, Copy, RefreshCw } from "lucide-react";
import {
  api,
  type AdminBillingAppeal,
  type AdminBillingOrder,
  type AdminCodeBatchDetail,
  type AdminDailyClose,
  type AdminMembershipCode,
  type AdminMembershipCodeBatch,
  type AdminOrderPayment,
  type AdminOpsTask,
  type AdminRefund,
  type AdminReferralOverview,
  type AdminShadowDiffSummary,
  type AdminUnmatchedTxn,
  type BillingOpsMetrics,
  type CloudAdminOverview,
  type CloudAdminTenant,
} from "../../api";
import BaseDialog from "../../BaseDialog";
import ConfirmDialog from "../../ConfirmDialog";
import { durationLabel, fmtDate, fmtDateTime, monthsLabel, tierName, tierSub, yuan } from "./membershipModel";
import { downloadBlob } from "../../download";
import AdminOrders from "./AdminOrders";
import AdminSwitch from "./AdminSwitch";
import IncidentAdmin from "./IncidentAdmin";

export type MembershipAdminSection = "membership" | "orders" | "codes" | "referrals" | "incidents";

type Notice = { kind: "success" | "error"; text: string };

const PAID_TIERS = ["starter", "plus", "pro", "max"];

/** 观察模式差异表的配额项中文名；未知 scope 原样展示。 */
const SHADOW_SCOPE_LABEL: Record<string, string> = {
  cloud_tasks: "云端任务数",
  cloud_accounts: "云端账号数",
  daily_cloud_runs: "每日执行次数",
  devices: "绑定设备数",
  log_retention_days: "日志保留天数",
  webhook: "Webhook 通知",
  batch_create: "批量创建",
  ai_daily_limit: "云端 AI 次数",
  // 已废弃的历史项：旧观察记录里可能还有 support_hours 行
  support_hours: "人工支持（已废弃）",
};

interface Props {
  section: MembershipAdminSection;
  target: string;
  overview: CloudAdminOverview;
  onReload: () => Promise<void>;
  onGoToPlatform: () => void;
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
export default function MembershipAdmin({ section, target, overview, onReload, onGoToPlatform }: Props) {
  const [notice, setNotice] = useState<Notice | null>(null);
  const [busy, setBusy] = useState("");
  const [memberQuery, setMemberQuery] = useState(section === "membership" && target !== "expiring" ? target : "");
  const [memberFilter, setMemberFilter] = useState(target === "expiring" ? target : "");
  const [memberTab, setMemberTab] = useState("members");
  const [codeTab, setCodeTab] = useState("list");
  const [refTab, setRefTab] = useState("relations");
  const [refQuery, setRefQuery] = useState("");
  const [codeQuery, setCodeQuery] = useState("");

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
  // 暂停 / 恢复单个会员权益（方案 §5.1 / §10）：必须填原因并二次确认
  const [suspendTarget, setSuspendTarget] = useState<{ tenant: CloudAdminTenant; suspend: boolean } | null>(null);
  const [suspendNote, setSuspendNote] = useState("");
  const [usageTz, setUsageTz] = useState("");
  const [shadowDays, setShadowDays] = useState(14);
  const [shadow, setShadow] = useState<AdminShadowDiffSummary | null>(null);

  // 订单与对账
  const [orderQuery, setOrderQuery] = useState(section === "orders" && target !== "unmatched" ? target : "");
  const [billingTab, setBillingTab] = useState(target === "unmatched" ? target : "orders");
  const [billingErrors, setBillingErrors] = useState<string[]>([]);
  const [billingLoading, setBillingLoading] = useState(false);
  const [orderLoading, setOrderLoading] = useState(false);
  const orderSeq = useRef(0);
  const billingSeq = useRef(0);
  const [orders, setOrders] = useState<AdminBillingOrder[] | null>(null);
  const [unmatched, setUnmatched] = useState<AdminUnmatchedTxn[] | null>(null);
  const [linkTargets, setLinkTargets] = useState<Record<number, string>>({});
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [refundTarget, setRefundTarget] = useState<AdminBillingOrder | null>(null);
  const [claimTarget, setClaimTarget] = useState<AdminBillingOrder | null>(null);
  const [appeals, setAppeals] = useState<AdminBillingAppeal[] | null>(null);
  const [closes, setCloses] = useState<AdminDailyClose[] | null>(null);
  const [refundTasks, setRefundTasks] = useState<AdminRefund[] | null>(null);
  const [opsTasks, setOpsTasks] = useState<AdminOpsTask[] | null>(null);
  const [opsMetrics, setOpsMetrics] = useState<BillingOpsMetrics | null>(null);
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
  const [codeAllowedEmail, setCodeAllowedEmail] = useState("");
  const [codePerUserLimit, setCodePerUserLimit] = useState("0");
  const [codeDaysCap, setCodeDaysCap] = useState("365");
  const [generated, setGenerated] = useState<string[]>([]);
  const [generatedBatch, setGeneratedBatch] = useState<{ id: number; key: string } | null>(null);
  const [copiedAll, setCopiedAll] = useState(false);
  const [generatedSaved, setGeneratedSaved] = useState(false);
  const [codes, setCodes] = useState<{ codes: AdminMembershipCode[]; summary: { unused: number; used: number; disabled: number } } | null>(null);
  const [codeBatches, setCodeBatches] = useState<AdminMembershipCodeBatch[]>([]);
  const [batchError, setBatchError] = useState("");
  const [batchDetail, setBatchDetail] = useState<AdminCodeBatchDetail | null>(null);
  const [confirmDisableBatch, setConfirmDisableBatch] = useState<AdminMembershipCodeBatch | null>(null);
  const [batchDisableNote, setBatchDisableNote] = useState("");

  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => setNotice(null), [section]);

  // 订单搜索独立刷新，避免每次查询都重载其他六个队列或被较早的响应覆盖。
  async function searchOrders(query: string) {
    const seq = ++orderSeq.current;
    setOrderQuery(query);
    setOrderLoading(true);
    try {
      const result = await api.adminListBillingOrders(query || undefined);
      if (!alive.current || seq !== orderSeq.current) return;
      setOrders(result.orders);
      setBillingErrors(prev => prev.filter(key => key !== "订单"));
    } catch {
      if (!alive.current || seq !== orderSeq.current) return;
      setOrders(null);
      setBillingErrors(prev => prev.includes("订单") ? prev : [...prev, "订单"]);
    } finally {
      if (alive.current && seq === orderSeq.current) setOrderLoading(false);
    }
  }

  async function loadBilling(query: string) {
    const seq = ++billingSeq.current;
    setBillingLoading(true);
    const orderRequest = searchOrders(query);
    const results = await Promise.allSettled([
      api.adminListUnmatched(), api.adminListBillingAppeals(), api.adminListDailyClose(),
      api.adminListRefunds(), api.adminListBillingTasks(), api.adminBillingMetrics(),
    ]);
    if (!alive.current || seq !== billingSeq.current) return;
    // 未读到的队列不能显示成已清空，其他可用的队列仍可处理。
    const [u, ap, dc, rf, tk, mt] = results;
    setUnmatched(u.status === "fulfilled" ? u.value.unmatched : null);
    setAppeals(ap.status === "fulfilled" ? ap.value.appeals : null);
    setCloses(dc.status === "fulfilled" ? dc.value.closes : null);
    setRefundTasks(rf.status === "fulfilled" ? rf.value.refunds : null);
    setOpsTasks(tk.status === "fulfilled" ? tk.value.tasks : null);
    setOpsMetrics(mt.status === "fulfilled" ? mt.value : null);
    const failed = ["流水", "申诉", "日终", "退款", "待办", "指标"].filter((_, i) => results[i].status === "rejected");
    setBillingErrors(prev => [...prev.filter(key => key === "订单"), ...failed]);
    setBillingLoading(false);
    await orderRequest;
  }

  async function completeRefundRow(row: AdminRefund) {
    const note = (notes["rf" + row.refund_no] ?? "").trim();
    const channelNo = (notes["rfno" + row.refund_no] ?? "").trim();
    if (!note) {
      setNotice({ kind: "error", text: "完成退款任务必须填写打款说明或流水号" });
      return;
    }
    await act("refund-" + row.refund_no, async () => {
      try {
        await api.adminCompleteRefund(row.refund_no, channelNo, note);
        setNotice({ kind: "success", text: `退款任务 ${row.refund_no} 已标记完成（线下已打款 ${yuan(row.amount_cents)}）。` });
        setNotes((m) => ({ ...m, ["rf" + row.refund_no]: "", ["rfno" + row.refund_no]: "" }));
        await loadBilling(orderQuery);
        await onReload();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function doneOpsTaskRow(row: AdminOpsTask) {
    const note = (notes["tk" + row.id] ?? "").trim();
    if (!note) {
      setNotice({ kind: "error", text: "标记任务已处理必须填写说明" });
      return;
    }
    await act("task-" + row.id, async () => {
      try {
        await api.adminDoneBillingTask(row.id, note);
        setNotice({ kind: "success", text: `运营任务 #${row.id}（${row.kind}）已标记为人工处理。` });
        setNotes((m) => ({ ...m, ["tk" + row.id]: "" }));
        await loadBilling(orderQuery);
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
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
      const [data, batches] = await Promise.all([
        api.adminListMembershipCodes(),
        // 批次接口单独容错：失败不能伪装成「没有批次」，要明确告诉管理员是加载失败
        api
          .adminListCodeBatches()
          .then((r) => ({ ok: true as const, batches: r.batches ?? [] as AdminMembershipCodeBatch[], error: "" }))
          .catch((e) => ({ ok: false as const, batches: [] as AdminMembershipCodeBatch[], error: String(e) })),
      ]);
      if (alive.current) {
        setCodes(data);
        setCodeBatches(batches.batches);
        setBatchError(batches.ok ? "" : batches.error);
      }
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  }

  async function viewBatch(b: AdminMembershipCodeBatch) {
    await act("batch-" + b.id, async () => {
      try {
        const d = await api.adminCodeBatchDetail(b.id);
        setBatchDetail(d);
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  async function disableBatch(b: AdminMembershipCodeBatch) {
    const note = batchDisableNote.trim();
    setConfirmDisableBatch(null);
    await act("disable-batch-" + b.id, async () => {
      try {
        const r = await api.adminDisableCodeBatch(b.id, note);
        setBatchDisableNote("");
        setNotice({
          kind: "success",
          text: r.disabled > 0 ? `批次 ${b.batch_key} 已停用，${r.disabled} 个未兑换的码已失效。` : `批次 ${b.batch_key} 已停用。`,
        });
        await loadCodes();
        if (batchDetail?.batch.id === b.id) {
          setBatchDetail(await api.adminCodeBatchDetail(b.id).catch(() => null));
        }
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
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

  async function loadShadow(days = shadowDays) {
    try {
      const data = await api.adminListShadowDiffs(days);
      if (alive.current) setShadow(data?.summary && Array.isArray(data.diffs) ? data : null);
    } catch {
      if (alive.current) setShadow(null);
    }
  }

  // 首次进入分区或切换分区时加载列表
  useEffect(() => {
    if (section === "membership") void loadShadow(shadowDays);
    if (section === "orders") void loadBilling(orderQuery);
    if (section === "codes") void loadCodes();
    if (section === "referrals") void loadReferrals();
    // 只在进入分区时执行一次；搜索由按钮触发
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [section]);

  const now = Date.now() / 1000;
  const members = overview.tenants.filter((t) =>
    (!memberFilter || (memberFilter === "expiring"
      ? t.current_period_end && t.current_period_end > now && t.current_period_end <= now + 7 * 86400
      : memberFilter === "suspended" ? t.suspended : (t.tier ?? t.plan) === memberFilter)) &&
    (t.email + " " + t.id + " " + tierName(t.tier ?? t.plan ?? "未提供套餐") + " " + (t.is_admin ? "管理员" : "用户"))
      .toLowerCase()
      .includes(memberQuery.trim().toLowerCase()),
  );
  const relations = referrals?.relations.filter(r => [r.id, r.inviter, r.invitee].join(" ").toLowerCase().includes(refQuery.trim().toLowerCase()));
  const visibleCodes = codes?.codes.filter(c => [c.id, tierName(c.tier), c.note].join(" ").toLowerCase().includes(codeQuery.trim().toLowerCase()));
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

  async function submitSuspend(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!suspendTarget) return;
    const note = suspendNote.trim();
    if (!note) {
      setNotice({ kind: "error", text: suspendTarget.suspend ? "暂停会员权益必须填写原因" : "恢复会员权益必须填写原因" });
      return;
    }
    const { tenant, suspend } = suspendTarget;
    await act("suspend-" + tenant.id, async () => {
      const r = await api.adminSetMembershipSuspend(tenant.id, suspend, note);
      setSuspendTarget(null);
      setSuspendNote("");
      setNotice({
        kind: "success",
        text: suspend
          ? `已暂停 ${tenant.email} 的会员权益（变更 ${r.changed} 个订阅，当前档位 ${tierName(r.tier)}${r.paused_tasks ? `，暂停 ${r.paused_tasks} 个超限云端任务` : ""}），用户已收到站内通知。`
          : `已恢复 ${tenant.email} 的会员权益（变更 ${r.changed} 个订阅，当前档位 ${tierName(r.tier)}${r.resumed_tasks ? `，恢复 ${r.resumed_tasks} 个暂停的云端任务` : ""}），用户已收到站内通知。`,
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
    // 原码只返回一次：上一批还没复制或下载就生成新批次，会把上一批原码从内存里冲掉
    if (generated.length > 0 && !copiedAll && !generatedSaved) {
      setNotice({
        kind: "error",
        text: "上一批兑换码还没复制或下载（原码只显示这一次）。请先保存后再生成新的一批。",
      });
      return;
    }
    const months = Math.max(0, Math.round(Number(codeMonths) || 0));
    const count = Math.max(1, Math.min(500, Math.round(Number(codeCount) || 1)));
    if (months <= 0) {
      setNotice({ kind: "error", text: "时长至少 1 个月" });
      return;
    }
    const perUserLimit = Math.round(Number(codePerUserLimit) || 0);
    if (!Number.isFinite(perUserLimit) || perUserLimit < 0 || perUserLimit > 50) {
      setNotice({ kind: "error", text: "每人最多兑换次数需在 0–50 之间（0 表示不限）" });
      return;
    }
    const userDaysCap = Math.round(Number(codeDaysCap) || 0);
    if (!Number.isFinite(userDaysCap) || userDaysCap < 1 || userDaysCap > 365) {
      setNotice({ kind: "error", text: "每人累计天数上限需在 1–365 天之间" });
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
        const r = await api.adminCreateCodeBatch({
          tier: codeTier,
          months,
          days: 0,
          count,
          expiresAt,
          note: codeNote.trim(),
          allowedEmail: codeAllowedEmail.trim(),
          perUserLimit,
          userDaysCap,
        });
        setGenerated(r.codes ?? []);
        setGeneratedBatch(r.batch_id ? { id: r.batch_id, key: r.batch_key ?? "" } : null);
        setCopiedAll(false);
        setGeneratedSaved(false);
        setNotice({
          kind: "success",
          text: `已生成 ${(r.codes ?? []).length} 个兑换码${r.batch_key ? `（批次 ${r.batch_key}）` : ""}，原码只显示这一次。`,
        });
        await loadCodes();
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    });
  }

  function downloadGenerated() {
    if (generated.length === 0) return;
    try {
      // 原码只在生成时返回一次：下载的是当前内存里的这批原码，之后无法从服务端取回
      const blob = new Blob([generated.join("\r\n") + "\r\n"], { type: "text/csv;charset=utf-8" });
      downloadBlob(blob, `timerbox-codes-${generatedBatch?.key || "batch"}.csv`);
      setGeneratedSaved(true);
    } catch {
      setNotice({ kind: "error", text: "当前环境不支持自动下载，请手动选中兑换码复制。" });
    }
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
      {section !== "incidents" && notice && (
        <p className={"cloud-msg cloud-msg-" + notice.kind} role={notice.kind === "error" ? "alert" : "status"}>
          {notice.text}
        </p>
      )}

      {section === "membership" && (
        <section id="cloud-admin-membership" role="tabpanel" aria-label="会员管理">
          <AdminSwitch label="会员操作" value={memberTab} onChange={setMemberTab}
            options={[["members", "会员列表"], ["grant", "批量赠送"], ["settings", "额度与设置"]]} />
          <div className="panel cloud-list cloud-admin-panel" hidden={memberTab !== "members"}>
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
                <div><span>永久会员</span><strong>{business.legacy}</strong></div>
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
              <select aria-label="会员筛选" value={memberFilter} onChange={e => setMemberFilter(e.target.value)}>
                <option value="">全部会员</option><option value="expiring">7 天内到期</option><option value="suspended">权益暂停</option>
                {[...new Set(overview.tenants.map(t => t.tier ?? t.plan))].map(t => t && <option value={t} key={t}>{tierName(t)}</option>)}
              </select>
              {(memberFilter || memberQuery) && <button className="btn btn-ghost btn-sm" onClick={() => { setMemberFilter(""); setMemberQuery(""); }}>清空</button>}
              <span className="cloud-admin-count">{members.length} / {overview.tenants.length} 个用户</span>
            </div>
            {overview.tenants.length === 0 && <p className="cloud-center-empty">还没有租户。</p>}
            {overview.tenants.length > 0 && members.length === 0 && <p className="cloud-center-empty">没有匹配的会员。</p>}
            {members.map((tenant: CloudAdminTenant) => {
              const tier = tenant.tier ?? tenant.plan ?? "未提供套餐";
              return (
                <div className="cloud-list-row" key={tenant.id}>
                  <div>
                    <strong>{tenant.email}</strong>
                    <small>
                      #{tenant.id} · {tenant.is_admin ? "管理员（不参与自动赠送）" : "用户"}
                      {tenant.suspended ? " · 会员权益已暂停" : ""}
                      {tenant.current_period_end
                        ? ` · 到期 ${fmtDate(tenant.current_period_end)}`
                        : tier === "legacy_pro" || tier === "legacy_invite"
                          ? " · 历史权益有效"
                          : tier === "未提供套餐" ? "" : " · 无到期时间"}
                    </small>
                  </div>
                  <div className="membership-unmatched-actions">
                    {tenant.suspended && <span className="tag tag-warn">已暂停</span>}
                    <TierBadge tier={tier} />
                    {!tenant.is_admin && (
                      <button
                        className="btn btn-ghost btn-sm"
                        type="button"
                        disabled={!!busy}
                        onClick={() => {
                          setSuspendNote("");
                          setSuspendTarget({ tenant, suspend: !tenant.suspended });
                        }}
                      >
                        {tenant.suspended ? "恢复权益" : "暂停权益"}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={memberTab !== "grant"}>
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

          <div className="panel cloud-list cloud-admin-panel" hidden={memberTab !== "grant"}>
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

          {memberTab === "settings" && <TrialAdmin enabled={!!enabled} />}
          <div className="panel cloud-list cloud-admin-panel" hidden={memberTab !== "settings"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">会员开关</p>
                <h2>灰度与开关</h2>
                <p>当前{overview.membership_enabled == null ? "状态未知" : enabled ? "已开启" : "关闭"}。会员开关统一在平台设置管理。</p>
              </div>
            </div>
            <button className="btn btn-ghost btn-sm" type="button" onClick={onGoToPlatform}>前往平台设置管理</button>
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={memberTab !== "settings"} id="membership-shadow-panel">
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">观察模式</p>
                <h2>权益计算观察</h2>
                <p>会员开关关闭期间，按自然日把「按新档位计算」与旧额度的差异写入只追加表；只记录配额项与额度数字，不含凭据内容，不改变实际配额。灰度打开前可据此查看会收紧多少用户、收紧哪些项。</p>
              </div>
              <div className="membership-unmatched-actions">
                <select
                  aria-label="观察窗口"
                  value={shadowDays}
                  onChange={(e) => {
                    const next = Number(e.target.value);
                    setShadowDays(next);
                    void loadShadow(next);
                  }}
                >
                  <option value={7}>近 7 天</option>
                  <option value={14}>近 14 天</option>
                  <option value={30}>近 30 天</option>
                </select>
                <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void loadShadow(shadowDays)}>
                  <RefreshCw size={14} aria-hidden="true" />刷新差异
                </button>
              </div>
            </div>
            {!shadow && <p className="cloud-admin-hint">暂无观察数据（或当前服务端未提供该只读接口）。</p>}
            {shadow && (
              <>
                <p className="cloud-admin-hint" role="status">
                  近 {shadow.window_days} 天（自 {shadow.from_day}）：受影响账号 {shadow.summary.tenants} 个，会被收紧 {shadow.summary.tighten_tenants} 个，共 {shadow.summary.records} 条差异记录。
                  {shadow.enabled
                    ? " 会员开关当前已开启，观察记录已停止新增。"
                    : " 会员开关当前关闭，实际配额保持旧口径。"}
                </p>
                {shadow.diffs.length === 0 && <p className="cloud-center-empty">窗口内没有记录到新旧额度差异。</p>}
                {shadow.diffs.length > 0 && (
                  <div className="membership-table-wrap">
                    <table className="membership-table" aria-label="观察模式差异明细">
                      <thead>
                        <tr><th>日期</th><th>配额项</th><th>旧额度</th><th>新额度</th><th>受影响账号</th><th>收紧</th><th>放宽</th></tr>
                      </thead>
                      <tbody>
                        {shadow.diffs.map((row, i) => (
                          <tr key={row.day + row.scope + i}>
                            <td>{row.day}</td>
                            <td>{SHADOW_SCOPE_LABEL[row.scope] ?? row.scope}</td>
                            <td>{row.old_limit}</td>
                            <td>{row.new_limit}</td>
                            <td>{row.tenants}</td>
                            <td>{row.tightened}</td>
                            <td>{row.loosened}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </>
            )}
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={memberTab !== "settings"}>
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
          <div className="admin-billing-head">
            <AdminSwitch label="订单处理" value={billingTab} onChange={setBillingTab} options={[
              ["orders", "订单"], ["unmatched", "流水", unmatched?.length], ["appeals", "申诉", appeals?.length],
              ["refunds", "退款", opsMetrics?.refunds_pending], ["tasks", "待办", opsMetrics?.tasks_open],
              ["daily", "日终"], ["metrics", "指标"],
            ]} />
            <button className="btn btn-ghost btn-sm" disabled={billingLoading || orderLoading || !!busy} onClick={() => void loadBilling(orderQuery)}>
              <RefreshCw size={14} />刷新
            </button>
          </div>
          {billingErrors.length > 0 && <p className="secondary-alert" role="alert">{billingErrors.join("、")}读取失败，请刷新重试。其他已加载的数据仍可查看。</p>}
          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "unmatched"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">支付与对账</p>
                <h2>待认领流水</h2>
                <p>未匹配到订单的入账流水。关联到订单必须填原因，金额必须与订单应付完全一致。</p>
              </div>
            </div>
            {unmatched === null && billingLoading && <p className="cloud-center-empty">正在读取待认领流水…</p>}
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

          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "appeals"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">用户申诉与退款申请</p>
                <h2>申诉处理</h2>
                <p>用户在订单记录或付款弹窗里提交的「已付款但未到账」「退款申请」。通过退款申请会自动按订单实付登记退款；驳回必须填原因。</p>
              </div>
            </div>
            {appeals === null && billingLoading && <p className="cloud-center-empty">正在读取申诉…</p>}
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

          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "metrics"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">支付健康指标</p>
                <h2>自动化观测</h2>
                <p>待认领、部分付款、退款与日终异常。</p>
              </div>
            </div>
            {opsMetrics && (
              <div className="cloud-admin-kpis">
                <article><strong>{opsMetrics.unmatched_pending}</strong><span>待认领流水</span></article>
                <article><strong>{opsMetrics.unmatched_pending_24h}</strong><span>24h 新增待认领</span></article>
                <article><strong>{opsMetrics.partial_open}</strong><span>部分付款待补差</span></article>
                <article><strong>{opsMetrics.closed_refund_due}</strong><span>已关闭待退款单</span></article>
                <article><strong>{opsMetrics.refunds_pending}</strong><span>待打款退款任务</span></article>
                <article><strong>{yuan(opsMetrics.refunds_pending_amount_cents)}</strong><span>待打款金额</span></article>
                <article><strong>{opsMetrics.daily_close_failed}</strong><span>日终失败待重试</span></article>
                <article><strong>{opsMetrics.tasks_open}{opsMetrics.tasks_overdue > 0 ? `（逾期 ${opsMetrics.tasks_overdue}）` : ""}</strong><span>待处理运营任务</span></article>
                <article><strong>{opsMetrics.paid_orders_24h}</strong><span>24h 已支付订单</span></article>
                <article><strong>{opsMetrics.unmatched_empty_payer_7d}</strong><span>7 天无付款人待认领</span></article>
              </div>
            )}
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "tasks"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">运营任务队列</p>
                <h2>待处理事项</h2>
                <p>系统自动派生：待认领、部分付款、待打款退款、日终失败；同一事项去重，解决后自动关闭，也可人工填写说明后标记已处理。</p>
              </div>
            </div>
            {opsTasks === null && billingLoading && <p className="cloud-center-empty">正在读取运营任务…</p>}
            {opsTasks !== null && opsTasks.length === 0 && <p className="cloud-center-empty">当前没有需要处理的支付运营任务。</p>}
            {(opsTasks ?? []).map((t) => (
              <div className="cloud-list-row membership-unmatched" key={t.id}>
                <div>
                  <strong>
                    #{t.id} · {t.kind === "unmatched" ? "待认领流水" : t.kind === "partial" ? "部分付款待补差" : t.kind === "refund" ? "待打款退款" : t.kind === "daily_close" ? "日终对账失败" : t.kind} · {t.ref_no}
                    {t.status === "open" ? <span className="tag tag-warn">待处理</span> : <span className="tag">{t.status === "auto_resolved" ? "已自动解决" : "已人工处理"}</span>}
                  </strong>
                  <small>{t.suggestion}</small>
                  <small className="muted">优先级 {t.priority} · 截止 {fmtDateTime(t.due_at)} · 创建 {fmtDateTime(t.created_at)}{t.resolved_by ? ` · 处理人 ${t.resolved_by}` : ""}</small>
                  {t.status === "open" && (
                    <div className="membership-unmatched-actions">
                      <input
                        className="membership-inline-input"
                        placeholder="处理说明（必填）"
                        aria-label={"任务 " + t.id + " 处理说明"}
                        value={notes["tk" + t.id] ?? ""}
                        onChange={(e) => setNotes((m) => ({ ...m, ["tk" + t.id]: e.target.value }))}
                      />
                      <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void doneOpsTaskRow(t)}>
                        标记已处理
                      </button>
                    </div>
                  )}
                </div>
              </div>
            ))}
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "refunds"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">退款任务</p>
                <h2>线下打款与退款记录</h2>
                <p>来源包括人工登记、撤销认领、部分付款超时关闭（closed_refund_due）与重复付款申请退款（duplicate）。线下转账完成后在此填写说明并标记完成；历史人工登记记录状态为 done。</p>
              </div>
            </div>
            {refundTasks === null && billingLoading && <p className="cloud-center-empty">正在读取退款任务…</p>}
            {refundTasks !== null && refundTasks.length === 0 && <p className="cloud-center-empty">还没有退款任务。</p>}
            {(refundTasks ?? []).map((r) => (
              <div className="cloud-list-row membership-unmatched" key={r.refund_no}>
                <div>
                  <strong>
                    {r.refund_no} · 订单 {r.order_no} · {yuan(r.amount_cents)}
                    <span className={"tag " + (r.status === "pending" ? "tag-warn" : "")}>{r.status === "pending" ? "待打款" : "已完成"}</span>
                    <span className="tag">{r.source === "manual" ? "人工登记" : r.source === "claim_revoke" ? "撤销认领" : r.source === "partial_closed" ? "部分付款超时关闭" : r.source === "duplicate" ? "重复付款" : r.source}</span>
                  </strong>
                  <small>
                    渠道/交易号 {r.channel_refund_no || r.trade_no || "—"} · 操作人 {r.operator || "—"} · 创建 {fmtDateTime(r.created_at)}
                    {r.resolved_at ? ` · 完成 ${fmtDateTime(r.resolved_at)}` : ""}
                    {r.note ? ` · 备注 ${r.note}` : ""}
                  </small>
                  {r.status === "pending" && (
                    <div className="membership-unmatched-actions">
                      <input
                        className="membership-inline-input"
                        placeholder="渠道退款流水号（可空）"
                        aria-label={"退款 " + r.refund_no + " 渠道流水号"}
                        value={notes["rfno" + r.refund_no] ?? ""}
                        onChange={(e) => setNotes((m) => ({ ...m, ["rfno" + r.refund_no]: e.target.value }))}
                      />
                      <input
                        className="membership-inline-input"
                        placeholder="打款说明（必填）"
                        aria-label={"退款 " + r.refund_no + " 打款说明"}
                        value={notes["rf" + r.refund_no] ?? ""}
                        onChange={(e) => setNotes((m) => ({ ...m, ["rf" + r.refund_no]: e.target.value }))}
                      />
                      <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void completeRefundRow(r)}>
                        {busy === "refund-" + r.refund_no ? "提交中…" : "标记已打款"}
                      </button>
                    </div>
                  )}
                </div>
              </div>
            ))}
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "daily"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">独立日终对账</p>
                <h2>每日核对记录</h2>
                <p>每天过零点后核对前一日：漏匹配流水、未关闭订单、已支付未结算订单与待认领流水。有异常会记入审计并在此列出。</p>
              </div>
            </div>
            {closes === null && billingLoading && <p className="cloud-center-empty">正在读取日终对账记录…</p>}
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
                    {c.status === "failed" ? ` · 查账失败（已重试 ${c.attempts ?? 0} 次，将自动补跑）` : ""}
                    {c.status === "skipped" ? " · 未配置支付宝查账已跳过" : ""}
                    {c.pending_orders > 0 ? ` · 未关闭订单 ${c.pending_orders}` : ""}
                    {c.unsettled_paid > 0 ? ` · 已支付未结算 ${c.unsettled_paid}` : ""}
                    {c.open_unmatched > 0 ? ` · 待认领未处理 ${c.open_unmatched}` : ""}
                  </small>
                  {c.alerts && <small className="membership-daily-close-alert">{c.alerts}</small>}
                </div>
              </div>
            ))}
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={billingTab !== "orders"}>
            <AdminOrders orders={orders} query={orderQuery} search={searchOrders} loading={orderLoading} refund={setRefundTarget} claim={setClaimTarget} />
          </div>
        </section>
      )}

      {section === "referrals" && (
        <section id="cloud-admin-referrals" role="tabpanel" aria-label="推荐运营">
          <AdminSwitch label="推荐操作" value={refTab} onChange={setRefTab}
            options={[["relations", "推荐记录", referrals?.stats.total], ["flags", "受限账号", referrals?.flags.length], ["rules", "数据与规则"]]} />
          <div className="panel cloud-list cloud-admin-panel" hidden={refTab !== "rules"}>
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
                {referrals.rule.version !== "purchase-v2" && <form className="cloud-admin-form" onSubmit={(e) => void saveReferralRule(e)} aria-label="推荐规则">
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
                </form>}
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

          <div className="panel cloud-list cloud-admin-panel" hidden={refTab !== "flags"}>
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

          <div className="panel cloud-list cloud-admin-panel" hidden={refTab !== "relations"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">推荐关系</p>
                <h2>最近推荐记录</h2>
                <p>邀请人、被邀请人、达成方式、奖励状态与风控状态。撤销奖励需填写原因，未使用的部分会收回并保留流水记录。</p>
              </div>
            </div>
            {referrals && referrals.relations.length === 0 && <p className="cloud-center-empty">还没有推荐关系。</p>}
            <div className="cloud-admin-list-tools">
              <input type="search" aria-label="搜索推荐关系" placeholder="编号、邀请人或被邀请人" value={refQuery} onChange={e => setRefQuery(e.target.value)} />
              <button className="btn btn-ghost btn-sm" onClick={() => void loadReferrals()}>刷新推荐</button>
            </div>
            {refQuery && !relations?.length && <p className="cloud-center-empty">没有匹配的推荐关系。</p>}
            {(relations ?? []).map((r) => (
              <div className="cloud-list-row membership-referral-row" key={r.id}>
                <div>
                  <strong>
                    #{r.id} · {r.inviter} → {r.invitee}
                    {r.signup_ip_hint ? <span className="tag tag-warn">同 IP 需复核（{r.same_ip_count}）</span> : null}
                  </strong>
                  <small>
                    {r.status === "pending" ? "待达成" : r.status === "achieved" ? "已达成" : "已拒绝"}
                    {r.achievement_by ? `（${r.achievement_by === "purchase" ? "首次付费" : r.achievement_by === "device" ? "首次绑定设备" : "完成云端任务"}）` : ""}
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
                    {r.risk_status !== "clean" ? ` · 风控：${r.risk_status === "refund_review" ? "已退款，待复核" : r.risk_status === "revoked" ? "已撤销并限制参与" : "拦截"}（${r.risk_reason}）` : ""}
                  </small>
                  {r.reward_status === "granted" && ["clean", "refund_review"].includes(r.risk_status) && (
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
          <AdminSwitch label="兑换码操作" value={codeTab} onChange={setCodeTab}
            options={[["list", "兑换码列表", codes?.codes.length], ["batches", "批次记录", codeBatches?.length], ["create", "生成兑换码"]]} />
          <div className="panel cloud-list cloud-admin-panel" hidden={codeTab !== "create"}>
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
              <label>
                指定用户邮箱（可空）
                <input
                  value={codeAllowedEmail}
                  onChange={(e) => setCodeAllowedEmail(e.target.value)}
                  placeholder="仅该用户可兑换"
                  spellCheck={false}
                />
              </label>
              <label>
                每人最多兑换次数（0 = 不限）
                <input type="number" min={0} max={50} value={codePerUserLimit} onChange={(e) => setCodePerUserLimit(e.target.value)} />
              </label>
              <label>
                本批次每人累计上限（天，≤365）
                <input type="number" min={1} max={365} value={codeDaysCap} onChange={(e) => setCodeDaysCap(e.target.value)} />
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
                <p className="hint">请现在复制或下载分发给用户。刷新后无法再次查看原码。</p>
                <div className="cloud-access-actions">
                  <button className="btn btn-ghost btn-sm" type="button" onClick={() => void copyGenerated()}>
                    {copiedAll ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                    {copiedAll ? "已复制全部" : "复制全部"}
                  </button>
                  <button className="btn btn-ghost btn-sm" type="button" onClick={downloadGenerated}>
                    下载原码 CSV
                  </button>
                </div>
              </div>
            )}
            <p className="membership-admin-note">用户侧入口在「云端中心 → 会员卡 → 兑换会员码」，先预览再确认；同一用户经所有兑换码累计获得时长不超过 365 天，各批次可另设本批次每人上限（只统计本批次兑换，不占用其它批次额度）。</p>
          </div>

          <div className="panel cloud-list cloud-admin-panel" hidden={codeTab !== "list"}>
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
            <div className="cloud-admin-list-tools">
              <input type="search" aria-label="搜索兑换码" placeholder="摘要、套餐或备注" value={codeQuery} onChange={e => setCodeQuery(e.target.value)} />
            </div>
            {codeQuery && !visibleCodes?.length && <p className="cloud-center-empty">没有匹配的兑换码。</p>}
            {codes && codes.codes.length === 0 && <p className="cloud-center-empty">还没有生成过兑换码。</p>}
            {!!visibleCodes?.length && (
              <div className="membership-table-wrap">
                <table className="membership-table">
                  <thead>
                    <tr><th>摘要</th><th>套餐</th><th>时长</th><th>状态</th><th>截止</th><th>备注</th><th /></tr>
                  </thead>
                  <tbody>
                    {visibleCodes.map((c) => (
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

          <div className="panel cloud-list cloud-admin-panel" hidden={codeTab !== "batches"}>
            <div className="cloud-admin-panel-head">
              <div>
                <p className="cloud-admin-eyebrow">批次</p>
                <h2>兑换码批次</h2>
                <p>按批次查看备注、限制与兑换情况；停用批次只影响未兑换的码。</p>
              </div>
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => void loadCodes()}>
                <RefreshCw size={14} aria-hidden="true" />刷新批次
              </button>
            </div>
            {batchError && (
              <p className="secondary-alert" role="alert">
                兑换码批次加载失败：{batchError}。当前云端版本可能不支持批次功能，可点「刷新批次」重试。
              </p>
            )}
            {!batchError && codeBatches.length === 0 && <p className="cloud-center-empty">还没有兑换码批次。</p>}
            {codeBatches.length > 0 && (
              <div className="membership-table-wrap">
                <table className="membership-table">
                  <thead>
                    <tr><th>批次</th><th>套餐 / 时长</th><th>状态</th><th>已用 / 未用 / 停用</th><th>限制</th><th>备注</th><th /></tr>
                  </thead>
                  <tbody>
                    {codeBatches.map((b) => (
                      <tr key={b.id}>
                        <td><code>{b.batch_key}</code></td>
                        <td>{tierName(b.tier)} · {durationLabel(b.months, b.days)}</td>
                        <td>
                          <span className={"secondary-badge " + (b.status === "disabled" ? "" : "ok")}>
                            {b.status === "disabled" ? "已停用" : "进行中"}
                          </span>
                        </td>
                        <td>{b.used} / {b.unused} / {b.disabled_codes}</td>
                        <td>
                          {[
                            b.allowed_email ? `仅 ${b.allowed_email}` : "",
                            b.per_user_limit > 0 ? `每人 ${b.per_user_limit} 次` : "每人次数不限",
                            `本批次每人累计 ${b.user_days_cap} 天内`,
                          ]
                            .filter(Boolean)
                            .join("；")}
                        </td>
                        <td>{b.note || "—"}</td>
                        <td>
                          <button className="btn btn-ghost btn-sm" type="button" onClick={() => void viewBatch(b)}>
                            查看名单
                          </button>
                          {b.status !== "disabled" && (
                            <button
                              className="btn btn-ghost btn-sm"
                              type="button"
                              disabled={!!busy}
                              onClick={() => {
                                setBatchDisableNote("");
                                setConfirmDisableBatch(b);
                              }}
                            >
                              停用批次
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            {batchDetail && (
              <div className="membership-batch-detail" role="region" aria-label="批次详情">
                <h3>批次 {batchDetail.batch.batch_key} 兑换情况</h3>
                <p>
                  已使用 {batchDetail.batch.used} · 未使用 {batchDetail.batch.unused} · 已停用 {batchDetail.batch.disabled_codes}
                  {batchDetail.batch.disabled_note ? `（停用说明：${batchDetail.batch.disabled_note}）` : ""}
                </p>
                {batchDetail.redemptions.length === 0 ? (
                  <p className="cloud-center-empty">该批次还没有兑换记录。</p>
                ) : (
                  <div className="membership-table-wrap">
                    <table className="membership-table">
                      <thead>
                        <tr><th>码摘要</th><th>用户</th><th>到账天数</th><th>兑换时间</th></tr>
                      </thead>
                      <tbody>
                        {batchDetail.redemptions.map((r) => (
                          <tr key={r.code_id + "-" + r.tenant_id}>
                            <td><code>{r.code_id}</code></td>
                            <td>{r.email}</td>
                            <td>{r.natural_days > 0 ? `${r.natural_days} 天` : `${r.days} 天`}</td>
                            <td>{fmtDateTime(r.redeemed_at)}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
                <p className="hint">
                  未使用的码 {batchDetail.codes.filter((c) => c.status === "unused").length} 个；服务端只保留摘要，原码无法再次查看。
                </p>
              </div>
            )}
          </div>
        </section>
      )}

      {confirmDisableBatch && (
        <ConfirmDialog
          title="停用这个兑换码批次？"
          confirmLabel="确认停用"
          onCancel={() => setConfirmDisableBatch(null)}
          onConfirm={() => void disableBatch(confirmDisableBatch)}
        >
          <p>
            批次 {confirmDisableBatch.batch_key} 中未兑换的 {confirmDisableBatch.unused} 个码将立即失效；已兑换的会员不受影响。
          </p>
          <label className="cloud-login-field">
            <span>停用说明（可空）</span>
            <input
              aria-label="批次停用说明"
              value={batchDisableNote}
              onChange={(e) => setBatchDisableNote(e.target.value)}
              placeholder="如 活动结束"
            />
          </label>
        </ConfirmDialog>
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
      {suspendTarget && (
        <BaseDialog
          className="location-dialog confirm-dialog"
          aria-label={suspendTarget.suspend ? "暂停会员权益" : "恢复会员权益"}
          onDismiss={() => setSuspendTarget(null)}
          blocked={!!busy}
        >
          <div className="panel cloud-login-card">
            <h2>{suspendTarget.suspend ? "暂停会员权益" : "恢复会员权益"}</h2>
            <p>
              {suspendTarget.tenant.email}（#{suspendTarget.tenant.id}，当前档位 {tierName(suspendTarget.tenant.tier ?? suspendTarget.tenant.plan ?? "free")}）。
              {suspendTarget.suspend
                ? "暂停后该用户所有有效订阅（含顺延段）挂起，立即回落到 Free 档位执行；超出的云端任务会暂停并释放排队预留，任务与凭据不删除。恢复后按原到期时间继续生效。"
                : "恢复后该用户的订阅回到原档位与到期时间继续生效，额度覆盖的暂停任务自动解除暂停。"}
            </p>
            <form className="cloud-admin-form" onSubmit={(e) => void submitSuspend(e)}>
              <label>
                原因（必填，会写入站内通知与审计）
                <input
                  value={suspendNote}
                  onChange={(e) => setSuspendNote(e.target.value)}
                  placeholder={suspendTarget.suspend ? "如 客服工单 #1234：疑似违规使用" : "如 复核无误，恢复权益"}
                  aria-label="暂停/恢复原因"
                />
              </label>
              <div className="dialog-actions">
                <button className="btn btn-ghost btn-sm" type="button" onClick={() => setSuspendTarget(null)} disabled={!!busy}>
                  取消
                </button>
                <button
                  className={"btn btn-sm " + (suspendTarget.suspend ? "btn-danger" : "btn-primary")}
                  type="submit"
                  disabled={!!busy}
                >
                  {busy === "suspend-" + suspendTarget.tenant.id
                    ? "处理中…"
                    : suspendTarget.suspend
                      ? "确认暂停权益"
                      : "确认恢复权益"}
                </button>
              </div>
            </form>
          </div>
        </BaseDialog>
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

      {claimTarget && (
        <ClaimAdminDialog
          order={claimTarget}
          onClose={() => setClaimTarget(null)}
          onDone={async (text) => {
            setClaimTarget(null);
            setNotice({ kind: "success", text });
            await loadBilling(orderQuery);
          }}
          onError={(text) => setNotice({ kind: "error", text })}
        />
      )}
    </div>
  );
}

const PAYMENT_KIND: Record<string, string> = { claim: "认领误付", topup: "补差到账", manual: "人工补齐" };

/** 订单认领/补差明细与处置（P1）：查看明细、关闭部分付款、人工补齐、一键撤销认领。 */
function ClaimAdminDialog({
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
  const [payments, setPayments] = useState<AdminOrderPayment[] | null>(null);
  const [note, setNote] = useState("");
  const [tradeNo, setTradeNo] = useState("");
  const [busy, setBusy] = useState("");

  useEffect(() => {
    let alive = true;
    api
      .adminListOrderPayments(order.order_no)
      .then((r) => {
        if (alive) setPayments(r.payments ?? []);
      })
      .catch((e) => {
        if (alive) {
          setPayments([]);
          onError(String(e));
        }
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [order.order_no]);

  async function run(kind: "close" | "settle" | "revoke") {
    if (!note.trim()) {
      onError("请填写处置原因");
      return;
    }
    if (kind === "settle" && !tradeNo.trim()) {
      onError("人工补齐必须填写已核对的支付宝交易号");
      return;
    }
    setBusy(kind);
    try {
      if (kind === "close") {
        await api.adminClosePartialOrder(order.order_no, note.trim());
        await onDone(`已关闭部分付款订单 ${order.order_no}，认领流水已释放回待认领。`);
      } else if (kind === "settle") {
        await api.adminSettlePartialOrder(order.order_no, tradeNo.trim(), note.trim());
        await onDone(`已人工补齐并结算订单 ${order.order_no}。`);
      } else {
        await api.adminRevokeClaimOrder(order.order_no, note.trim());
        await onDone(`已撤销订单 ${order.order_no} 的认领并处理退款/订阅。`);
      }
    } catch (e) {
      onError(String(e));
      setBusy("");
    }
  }

  const activeCount = (payments ?? []).filter((p) => p.released_at == null).length;

  return (
    <BaseDialog className="location-dialog confirm-dialog" aria-label="认领明细" onDismiss={onClose} blocked={!!busy}>
      <div className="panel cloud-login-card">
        <h2>认领与补差明细</h2>
        <p>
          订单 {order.order_no} · {order.email} · {order.tier_name} {monthsLabel(order.months)} · 应付 {yuan(order.pay_cents)}
          {order.status === "partial" ? ` · 已认领 ${yuan(order.paid_cents ?? 0)} · 待补差 ${yuan(order.topup_cents ?? 0)}` : ""}
        </p>
        {payments === null ? (
          <p className="hint">正在读取支付明细…</p>
        ) : payments.length === 0 ? (
          <p className="hint">该订单没有认领/补差支付明细。</p>
        ) : (
          <div className="membership-table-wrap">
            <table className="membership-table">
              <thead>
                <tr><th>类型</th><th>金额</th><th>交易号</th><th>付款账号</th><th>时间</th><th>说明</th></tr>
              </thead>
              <tbody>
                {payments.map((p) => (
                  <tr key={p.id}>
                    <td>{PAYMENT_KIND[p.kind] ?? p.kind}{p.released_at != null ? <span className="tag tag-warn">已释放</span> : null}</td>
                    <td>{yuan(p.amount_cents)}</td>
                    <td><code>{p.trade_no}</code></td>
                    <td>{p.payer_account || "—"}</td>
                    <td>{fmtDateTime(p.paid_at)}</td>
                    <td>{p.note || p.operator || "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        <label className="cloud-login-field">
          <span>处置原因（必填）</span>
          <input value={note} onChange={(e) => setNote(e.target.value)} placeholder="如 长期未补差关闭 / 已核对代付流水" />
        </label>
        {order.status === "partial" && (
          <label className="cloud-login-field">
            <span>人工补齐的交易号（人工补齐时必填）</span>
            <input value={tradeNo} onChange={(e) => setTradeNo(e.target.value)} placeholder="待认领流水中的支付宝交易号" />
          </label>
        )}
        <div className="cloud-access-actions">
          <button className="btn btn-ghost" type="button" onClick={onClose} disabled={!!busy}>取消</button>
          {order.status === "partial" && (
            <>
              <button className="btn btn-ghost" type="button" onClick={() => void run("close")} disabled={!!busy}>
                {busy === "close" ? "关闭中…" : "关闭部分付款订单"}
              </button>
              <button className="btn btn-primary" type="button" onClick={() => void run("settle")} disabled={!!busy}>
                {busy === "settle" ? "补齐中…" : "人工补齐并结算"}
              </button>
            </>
          )}
          {order.status !== "partial" && activeCount > 0 && (
            <button className="btn btn-danger" type="button" onClick={() => void run("revoke")} disabled={!!busy}>
              {busy === "revoke" ? "撤销中…" : "撤销认领（退款并停订阅）"}
            </button>
          )}
        </div>
      </div>
    </BaseDialog>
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
  const refundable = order.paid_cents || order.pay_cents;
  const [amount, setAmount] = useState(() => centsInput(order.paid_cents || order.pay_cents));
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
    if (cents > refundable) {
      onError(`退款金额不能超过实付金额（${yuan(refundable)}）`);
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
          订单 {order.order_no} · {order.email} · {order.tier_name} {monthsLabel(order.months)} · 实付 {yuan(refundable)}。
          首版没有 API 原路退款，这里只记录退款结果；请先在支付宝完成退款。退款会撤销该订单发放的订阅权益，并重算叠加订阅（普适规则见方案 §4.5）。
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
