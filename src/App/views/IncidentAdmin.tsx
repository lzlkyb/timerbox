import { useCallback, useEffect, useRef, useState } from "react";
import { CloudOff, RefreshCw } from "lucide-react";
import {
  api,
  type CloudAdminOverview,
  type ServiceIncident,
  type ServiceIncidentBatchDetail,
  type ServiceIncidentCandidate,
  type ServiceIncidentCandidates,
  type ServiceIncidentOverview,
} from "../../api";
import AdminSwitch from "./AdminSwitch";
import ConfirmDialog from "../../ConfirmDialog";
import { downloadBlob } from "../../download";
import { fmtDateTime, tierName } from "./membershipModel";

type Notice = { kind: "success" | "error"; text: string };

const PAID_TIERS = ["starter", "plus", "pro", "max"];

const SCOPE_LABELS: Record<string, string> = {
  single: "单用户异常",
  regional: "区域性 / 部分用户不可用",
  global: "大面积不可用 / 核心任务中断",
  severe: "严重事件（单独方案）",
};

const BASIS_LABELS: Record<string, string> = {
  failed_jobs: "失败作业",
  runs: "失败运行记录",
  devices: "设备在线",
  manual: "手动追加",
  all_active: "全部活跃账号",
};

/** 把 datetime-local 输入转为 Unix 秒；空串返回 0。 */
function toTs(local: string): number {
  if (!local) return 0;
  const ms = new Date(local).getTime();
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : 0;
}

/** Unix 秒转 datetime-local 输入值（本地时区）。 */
function toLocalInput(ts: number): string {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function statusLabel(status: string): string {
  return status === "open" ? "处理中" : status === "resolved" ? "已恢复" : status === "closed" ? "已关闭" : status;
}

function batchStatusLabel(status: string): string {
  return status === "open" ? "待发放" : status === "running" ? "发放中" : status === "done" ? "全部成功" : status === "partial" ? "部分失败" : status;
}

function durationText(months: number, days: number): string {
  return months > 0 ? `${months} 个月` : `${days} 天`;
}

interface Props {
  overview: CloudAdminOverview;
  onNotice: (n: Notice | null) => void;
}

/**
 * 管理端「补偿管理」分区（方案 §3.12）：
 * 故障事件 → 受影响用户候选名单预览（按失败作业 / 运行记录 / 设备在线）→ 补偿批次（档位+时长+公开说明）
 * → 发放（大范围/高金额二次确认）→ 失败项重试 → 导出 CSV → 单用户手工补偿。
 * 独立成块，避免会员运营主文件继续膨胀。
 */
export default function IncidentAdmin({ overview, onNotice }: Props) {
  const [data, setData] = useState<ServiceIncidentOverview | null>(null);
  const [busy, setBusy] = useState("");
  const [notice, setNoticeLocal] = useState<Notice | null>(null);
  const [detailId, setDetailId] = useState<number | null>(null);
  const [detail, setDetail] = useState<ServiceIncidentBatchDetail | null>(null);
  const alive = useRef(true);

  // 事件表单
  const [incTitle, setIncTitle] = useState("");
  const [incScope, setIncScope] = useState("regional");
  const [incStart, setIncStart] = useState(() => toLocalInput(Math.floor(Date.now() / 1000) - 3600));
  const [incEnd, setIncEnd] = useState("");
  const [incOwner, setIncOwner] = useState("");
  const [incRoot, setIncRoot] = useState("");
  const [incRecovery, setIncRecovery] = useState("");
  const [incPublic, setIncPublic] = useState("");

  // 候选名单与批次
  const [tab, setTab] = useState("events");
  const [selectedIncident, setSelectedIncident] = useState<number | null>(null);
  const [include, setInclude] = useState<Record<string, boolean>>({ failed_jobs: true, runs: true, devices: true });
  const [extraIds, setExtraIds] = useState("");
  const [candidates, setCandidates] = useState<ServiceIncidentCandidates | null>(null);
  const [picked, setPicked] = useState<Record<number, boolean>>({});
  const [batchTier, setBatchTier] = useState("starter");
  const [batchMonths, setBatchMonths] = useState("0");
  const [batchDays, setBatchDays] = useState("7");
  const [batchPublic, setBatchPublic] = useState("");
  const [batchReason, setBatchReason] = useState("");

  // 单用户补偿
  const [manualId, setManualId] = useState("");
  const [manualTier, setManualTier] = useState("plus");
  const [manualPeriod, setManualPeriod] = useState("days3");
  const [manualReason, setManualReason] = useState("");
  const [manualTicket, setManualTicket] = useState("");
  const [manualPublic, setManualPublic] = useState("");

  const [confirmRun, setConfirmRun] = useState<ServiceIncidentBatchDetail | null>(null);

  function say(n: Notice | null) {
    setNoticeLocal(n);
    onNotice(n);
  }

  const load = useCallback(async () => {
    try {
      const d = await api.adminListIncidents();
      if (!alive.current) return;
      setData(d);
      setSelectedIncident((cur) => cur ?? d.incidents[0]?.id ?? null);
    } catch (e) {
      if (alive.current) say({ kind: "error", text: String(e) });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    alive.current = true;
    void load();
    return () => {
      alive.current = false;
    };
  }, [load]);

  async function act(key: string, fn: () => Promise<void>) {
    if (busy) return;
    setBusy(key);
    try {
      await fn();
    } catch (e) {
      say({ kind: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function createIncident(e: React.FormEvent) {
    e.preventDefault();
    const title = incTitle.trim();
    if (!title) {
      say({ kind: "error", text: "请填写故障事件标题" });
      return;
    }
    const started = toTs(incStart);
    if (!started) {
      say({ kind: "error", text: "请填写故障开始时间" });
      return;
    }
    await act("incident-create", async () => {
      try {
        const r = await api.adminCreateIncident({
          title,
          scope: incScope,
          startedAt: started,
          endedAt: toTs(incEnd),
          rootCause: incRoot,
          recoveryNote: incRecovery,
          owner: incOwner,
          publicNote: incPublic,
        });
        say({ kind: "success", text: `已创建故障事件 #${r.id}，可继续预览受影响用户并建立补偿批次。` });
        setSelectedIncident(r.id);
        setCandidates(null);
        setPicked({});
        setTab("preview");
        setIncTitle("");
        setIncEnd("");
        setIncRoot("");
        setIncRecovery("");
        setIncPublic("");
        // 用新事件的时间窗口作为候选名单窗口
        setIncStart(toLocalInput(started));
        await load();
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  async function updateIncident(id: number, body: Parameters<typeof api.adminUpdateIncident>[1], okText: string) {
    await act("incident-update-" + id, async () => {
      try {
        await api.adminUpdateIncident(id, body);
        say({ kind: "success", text: okText });
        await load();
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  async function preview() {
    const inc = data?.incidents.find((i) => i.id === selectedIncident);
    if (!inc) {
      say({ kind: "error", text: "请先选择一个故障事件" });
      return;
    }
    const extra = extraIds
      .split(/[\s,，]+/)
      .map((x) => Number(x.trim()))
      .filter((n) => Number.isInteger(n) && n > 0);
    const basis = Object.entries(include)
      .filter(([, on]) => on)
      .map(([k]) => k);
    await act("candidates", async () => {
      try {
        const r = await api.adminIncidentCandidates({
          startedAt: inc.started_at,
          endedAt: inc.ended_at,
          include: basis,
          tenantIds: extra,
        });
        setCandidates(r);
        const next: Record<number, boolean> = {};
        for (const c of r.candidates) next[c.tenant_id] = true;
        setPicked(next);
        say({ kind: "success", text: `找到 ${r.total} 位受影响用户（${r.summary}），可逐项勾选后建立补偿批次。` });
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  function toggleCandidate(id: number) {
    setPicked((m) => ({ ...m, [id]: !m[id] }));
  }

  const pickedIds = (candidates?.candidates ?? [])
    .filter((c: ServiceIncidentCandidate) => picked[c.tenant_id])
    .map((c) => c.tenant_id);

  async function createBatch(e: React.FormEvent) {
    e.preventDefault();
    if (!selectedIncident) {
      say({ kind: "error", text: "请先选择故障事件" });
      return;
    }
    if (pickedIds.length === 0) {
      say({ kind: "error", text: "请先预览候选名单并勾选至少一位受影响用户" });
      return;
    }
    const months = Math.round(Number(batchMonths) || 0);
    const days = Math.round(Number(batchDays) || 0);
    if (months <= 0 && days <= 0) {
      say({ kind: "error", text: "补偿时长必须填写月数或天数" });
      return;
    }
    if (months > 0 && days > 0) {
      say({ kind: "error", text: "时长只能选月数或天数其中一种（另一项填 0）" });
      return;
    }
    if (!batchPublic.trim()) {
      say({ kind: "error", text: "请填写给用户看的公开说明" });
      return;
    }
    if (!batchReason.trim()) {
      say({ kind: "error", text: "请填写内部原因" });
      return;
    }
    await act("batch-create", async () => {
      try {
        const r = await api.adminCreateIncidentBatch({
          incidentId: selectedIncident,
          tier: batchTier,
          days: months > 0 ? 0 : days,
          months,
          scope: monthScope(months, days),
          publicNote: batchPublic.trim(),
          reason: batchReason.trim(),
          tenantIds: pickedIds,
        });
        say({
          kind: "success",
          text: `已生成补偿批次 ${r.batch.batch_key}（${tierName(batchTier)} ${durationText(months, days)}，${pickedIds.length} 人）。确认无误后点「发放批次」。`,
        });
        setBatchPublic("");
        setBatchReason("");
        await load();
        setTab("batches");
        await openDetail(r.batch.id);
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  function monthScope(months: number, days: number): string {
    return months > 0 ? `m${months}` : `d${days}`;
  }

  async function openDetail(id: number) {
    await act("detail-" + id, async () => {
      try {
        const d = await api.adminIncidentBatch(id);
        if (!alive.current) return;
        setDetailId(id);
        setDetail(d);
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  async function runBatch(b: { id: number; batch_key: string }, confirm: boolean) {
    await act("run-" + b.id, async () => {
      try {
        const r = await api.adminRunIncidentBatch(b.id, confirm);
        say({
          kind: "success",
          text: `批次 ${b.batch_key} 已处理：成功 ${r.granted} 人、失败 ${r.failed} 人、跳过 ${r.skipped} 人（${batchStatusLabel(r.status)}）。`,
        });
        setConfirmRun(null);
        await load();
        if (detailId === b.id) await openDetail(b.id);
      } catch (err) {
        setConfirmRun(null);
        say({ kind: "error", text: String(err) });
      }
    });
  }

  async function retryBatch(b: { id: number; batch_key: string }) {
    await act("retry-" + b.id, async () => {
      try {
        const r = await api.adminRetryIncidentBatch(b.id);
        say({
          kind: "success",
          text: `批次 ${b.batch_key} 重试完成：成功 ${r.granted} 人、仍失败 ${r.failed} 人、跳过 ${r.skipped} 人。`,
        });
        await load();
        if (detailId === b.id) await openDetail(b.id);
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  async function exportBatch(b: { id: number; batch_key: string }) {
    await act("export-" + b.id, async () => {
      try {
        const r = await api.adminExportIncidentBatch(b.id);
        const blob = new Blob([r.csv], { type: "text/csv;charset=utf-8" });
        downloadBlob(blob, `${b.batch_key.replace(/[^a-zA-Z0-9_-]/g, "_")}.csv`);
        const rows = Math.max(0, r.csv.split("\n").filter((l) => l.trim()).length - 1);
        say({ kind: "success", text: `已导出 ${rows} 条补偿结果（CSV）。` });
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  async function manualCompensate(e: React.FormEvent) {
    e.preventDefault();
    const tenantId = Number(manualId.trim());
    if (!Number.isInteger(tenantId) || tenantId <= 0) {
      say({ kind: "error", text: "请填写有效的用户 ID（账号 #）" });
      return;
    }
    if (!manualReason.trim()) {
      say({ kind: "error", text: "单用户补偿必须填写原因" });
      return;
    }
    if (!selectedIncident && !manualTicket.trim()) {
      say({ kind: "error", text: "单用户补偿必须关联故障事件或填写客服工单号" });
      return;
    }
    const [kind, num] = manualPeriod.split(":");
    const days = kind === "d" ? Number(num) : 0;
    const months = kind === "m" ? Number(num) : 0;
    await act("manual", async () => {
      try {
        const r = await api.adminCompensateUser({
          tenantId,
          tier: manualTier,
          days,
          months,
          reason: manualReason.trim(),
          incidentId: selectedIncident,
          ticket: manualTicket.trim(),
          publicNote: manualPublic.trim(),
        });
        say({
          kind: "success",
          text: r.already
            ? `账号 #${tenantId} 的这笔手工补偿此前已发放（${r.batch_key}），未重复增加时长。`
            : `已为账号 #${tenantId} 手工补偿 ${tierName(manualTier)} ${durationText(months, days)}，有效期至 ${fmtDateTime(r.ends_at)}，并写入通知。`,
        });
        setManualId("");
        setManualReason("");
        setManualTicket("");
        setManualPublic("");
        await load();
      } catch (err) {
        say({ kind: "error", text: String(err) });
      }
    });
  }

  const incidents = data?.incidents ?? [];
  const batches = data?.batches ?? [];
  const current = incidents.find((i) => i.id === selectedIncident) ?? null;
  const members = overview.tenants.filter((t) => !t.is_admin);

  return (
    <section id="cloud-admin-incidents" role="tabpanel" aria-label="补偿管理">
      <AdminSwitch label="补偿操作" value={tab} onChange={setTab} options={[
        ["events", "事件记录", incidents.length], ["create", "新建事件"], ["preview", "批量补偿"],
        ["batches", "批次发放", batches.length], ["single", "单人补偿"],
      ]} />
      {current && (tab === "preview" || tab === "single") && <div className="admin-billing-head">
        <strong>当前事件 #{current.id} · {current.title}</strong>
        <button className="btn btn-ghost btn-sm" onClick={() => setTab("events")}>切换事件</button>
      </div>}
      {notice && (
        <p className={"cloud-msg cloud-msg-" + notice.kind} role={notice.kind === "error" ? "alert" : "status"}>
          {notice.text}
        </p>
      )}

      <div className="panel cloud-list cloud-admin-panel" hidden={tab !== "create"}>
        <div className="cloud-admin-panel-head">
          <div>
            <p className="cloud-admin-eyebrow">系统故障补偿</p>
            <h2>故障事件与补偿</h2>
            <p>
              故障导致用户无法正常使用云端服务时提供会员时长补偿：补偿从当前有效期末接续（免费或已过期用户从发放时刻开始），
              不生成订单、不自动续费、不影响首购资格；同一批次按租户幂等，重试只补失败项。
            </p>
          </div>
          <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void load()}>
            <RefreshCw size={14} aria-hidden="true" />刷新
          </button>
        </div>

        <form className="cloud-admin-form" onSubmit={(e) => void createIncident(e)} aria-label="创建故障事件">
          <label>
            标题（必填）
            <input value={incTitle} onChange={(e) => setIncTitle(e.target.value)} placeholder="如 Step 同步服务中断" aria-label="故障事件标题" />
          </label>
          <label>
            影响范围
            <select value={incScope} onChange={(e) => setIncScope(e.target.value)} aria-label="故障影响范围">
              {(data?.scopes ?? []).map((s) => (
                <option key={s.id} value={s.id}>{s.label}</option>
              ))}
            </select>
          </label>
          <label>
            故障开始时间
            <input type="datetime-local" value={incStart} onChange={(e) => setIncStart(e.target.value)} aria-label="故障开始时间" />
          </label>
          <label>
            恢复时间（可后补）
            <input type="datetime-local" value={incEnd} onChange={(e) => setIncEnd(e.target.value)} aria-label="故障恢复时间" />
          </label>
          <label>
            负责人
            <input value={incOwner} onChange={(e) => setIncOwner(e.target.value)} placeholder="值班人" aria-label="故障负责人" />
          </label>
          <label>
            根因（内部）
            <input value={incRoot} onChange={(e) => setIncRoot(e.target.value)} placeholder="如 上游证书过期" aria-label="故障根因" />
          </label>
          <label>
            公开说明（选填）
            <input value={incPublic} onChange={(e) => setIncPublic(e.target.value)} placeholder="会出现在通知里" aria-label="故障公开说明" />
          </label>
          <button className="btn btn-sm" type="submit" disabled={!!busy}>
            {busy === "incident-create" ? "创建中…" : "创建故障事件"}
          </button>
        </form>
        <p className="membership-admin-note">
          {data?.scopes?.find((s) => s.id === incScope)?.hint ?? "具体天数由管理员根据事件影响确认，表格是运营起始建议，不是对外承诺。"}
          ；Max 故障补偿 Max，免费用户补偿 Starter。
        </p>
      </div>

      <div className="panel cloud-list cloud-admin-panel" hidden={tab !== "events"}>
        <div className="cloud-admin-panel-head">
          <div>
            <p className="cloud-admin-eyebrow">故障事件</p>
            <h2>最近事件</h2>
            <p>选择事件后可预览受影响用户并建立补偿批次；关闭后不能再建新批次，但已有批次仍可重试失败项。</p>
          </div>
        </div>
        {incidents.length === 0 && <p className="cloud-center-empty">还没有故障事件。创建事件后即可生成受影响用户名单并批量补偿。</p>}
        {incidents.map((i: ServiceIncident) => (
          <div className={`cloud-list-row membership-incident${selectedIncident === i.id ? " is-selected" : ""}`} key={i.id}>
            <div>
              <strong>
                <button
                  className="btn btn-ghost btn-sm"
                  type="button"
                  onClick={() => {
                    setSelectedIncident(i.id);
                    setCandidates(null);
                    setPicked({});
                  }}
                >
                  #{i.id} · {i.title}
                </button>
                <span className={"tag" + (i.status === "open" ? " tag-warn" : "")}>{statusLabel(i.status)}</span>
                <span className="tag">{SCOPE_LABELS[i.scope] ?? i.scope}</span>
                {selectedIncident === i.id && <span className="tag">当前选中</span>}
              </strong>
              <small>
                {fmtDateTime(i.started_at)} 至 {i.ended_at > 0 ? fmtDateTime(i.ended_at) : "尚未恢复"}
                {i.owner ? ` · 负责人 ${i.owner}` : ""}
                {i.root_cause ? ` · 根因：${i.root_cause}` : ""}
                {i.batch_count ? ` · 已有 ${i.batch_count} 个补偿批次` : ""}
              </small>
              {i.policy && <small>建议：{i.policy}</small>}
            </div>
            {i.status !== "closed" && (
              <div className="membership-unmatched-actions">
                {i.ended_at === 0 && (
                  <button
                    className="btn btn-ghost btn-sm"
                    type="button"
                    disabled={!!busy}
                    onClick={() => void updateIncident(i.id, { endedAt: Math.floor(Date.now() / 1000), recoveryNote: "已恢复" }, `事件 #${i.id} 已标记恢复。`)}
                  >
                    标记已恢复
                  </button>
                )}
                <button
                  className="btn btn-ghost btn-sm"
                  type="button"
                  disabled={!!busy || i.ended_at === 0}
                  onClick={() => void updateIncident(i.id, { close: true }, `事件 #${i.id} 已关闭。`)}
                >
                  关闭事件
                </button>
              </div>
            )}
          </div>
        ))}
      </div>

      <div className="panel cloud-list cloud-admin-panel" hidden={tab !== "preview"}>
        <div className="cloud-admin-panel-head">
          <div>
            <p className="cloud-admin-eyebrow">受影响用户</p>
            <h2>候选名单预览</h2>
            <p>
              根据故障时间段内的失败作业、失败运行记录或设备在线（故障前 24 小时内最后在线）生成名单，只含普通、正常、非测试邮箱账号；
              管理员、封禁账号和测试账号不会自动进入名单。同 IP 不单独作为判定依据。
            </p>
          </div>
        </div>
        <div className="cloud-admin-list-tools">
          <label className="cloud-admin-search">
            <span>追加用户 ID（逗号分隔，可空）</span>
            <input value={extraIds} onChange={(e) => setExtraIds(e.target.value)} placeholder="如 12, 34" aria-label="追加用户 ID" />
          </label>
          {(["failed_jobs", "runs", "devices"] as const).map((k) => (
            <label key={k} className="membership-inline-check">
              <input
                type="checkbox"
                checked={!!include[k]}
                onChange={(e) => setInclude((m) => ({ ...m, [k]: e.target.checked }))}
                aria-label={"依据：" + BASIS_LABELS[k]}
              />
              {BASIS_LABELS[k]}
            </label>
          ))}
          <button className="btn btn-sm" type="button" disabled={!!busy || !current} onClick={() => void preview()}>
            {busy === "candidates" ? "生成中…" : "生成候选名单"}
          </button>
        </div>
        {!current && <p className="cloud-center-empty">请先选择或创建一个故障事件。</p>}
        {candidates && (
          <>
            <p className="membership-admin-note">
              窗口：{fmtDateTime(candidates.window.started_at)} 至 {fmtDateTime(candidates.window.ended_at)} · 共 {candidates.total} 人（{candidates.summary}）
              {candidates.groups.map((g) => ` · 建议补 ${g.tier_name} ${g.count} 人`).join("")}
            </p>
            {candidates.total === 0 && <p className="cloud-center-empty">这个窗口内没有符合条件的受影响用户，可调整依据或手动追加用户 ID。</p>}
            {(candidates.candidates ?? []).map((c) => (
              <div className={"cloud-list-row membership-incident-candidate" + (picked[c.tenant_id] ? " is-selected" : "")} key={c.tenant_id}>
                <div>
                  <strong>
                    <input
                      type="checkbox"
                      checked={!!picked[c.tenant_id]}
                      onChange={() => toggleCandidate(c.tenant_id)}
                      aria-label={"选中用户 " + c.email}
                    />
                    #{c.tenant_id} · {c.email}
                    <span className="tag">当前 {tierName(c.tier)}</span>
                    <span className="tag tag-warn">建议补 {tierName(c.suggested_tier)}</span>
                  </strong>
                  <small>
                    依据：{c.basis.split(",").map((b) => BASIS_LABELS[b] ?? b).join("、")}
                    {c.evidence > 0 ? ` · ${c.evidence} 条记录` : ""}
                  </small>
                </div>
                <div className="membership-unmatched-actions">
                  <button
                    className="btn btn-ghost btn-sm"
                    type="button"
                    onClick={() => {
                      setBatchTier(c.suggested_tier);
                      setBatchDays(c.suggested_tier === "starter" ? "7" : "30");
                      setBatchMonths("0");
                    }}
                  >
                    用它建议的档位
                  </button>
                </div>
              </div>
            ))}
          </>
        )}
      </div>

      <div className="panel cloud-list cloud-admin-panel" hidden={tab !== "preview"}>
        <div className="cloud-admin-panel-head">
          <div>
            <p className="cloud-admin-eyebrow">补偿批次</p>
            <h2>建立批次</h2>
            <p>
              选择补偿档位与时长、填公开说明（出现在通知里）与内部原因。批次只生成名单，不会立即发放；点「发放批次」才真正加时长并发通知。
              人数超过 50 或单批总时长较大时需要二次确认。已勾选 {pickedIds.length} 人。
            </p>
          </div>
        </div>
        <form className="cloud-admin-form" onSubmit={(e) => void createBatch(e)} aria-label="创建补偿批次">
          <label>
            补偿档位
            <select value={batchTier} onChange={(e) => setBatchTier(e.target.value)} aria-label="补偿档位">
              {PAID_TIERS.map((t) => (
                <option key={t} value={t}>{tierName(t)}</option>
              ))}
            </select>
          </label>
          <label>
            月数（与天数二选一，另一项填 0）
            <input value={batchMonths} onChange={(e) => setBatchMonths(e.target.value)} inputMode="numeric" aria-label="补偿月数" />
          </label>
          <label>
            天数
            <input value={batchDays} onChange={(e) => setBatchDays(e.target.value)} inputMode="numeric" aria-label="补偿天数" />
          </label>
          <label>
            公开说明（必填）
            <input value={batchPublic} onChange={(e) => setBatchPublic(e.target.value)} placeholder="如 对受影响期间无法同步的用户补偿 7 天 Starter。" aria-label="补偿公开说明" />
          </label>
          <label>
            内部原因（必填）
            <input value={batchReason} onChange={(e) => setBatchReason(e.target.value)} placeholder="如 区域故障，按受影响时档位补偿" aria-label="补偿内部原因" />
          </label>
          <button className="btn btn-sm" type="submit" disabled={!!busy}>
            {busy === "batch-create" ? "生成中…" : "生成补偿批次"}
          </button>
        </form>
      </div>

      <div className="panel cloud-list cloud-admin-panel" hidden={tab !== "batches"}>
        <div className="cloud-admin-panel-head">
          <div>
            <p className="cloud-admin-eyebrow">已建批次</p>
            <h2>发放、重试与导出</h2>
            <p>查看每个批次成功 / 失败 / 已通知 / 未读统计；失败项保留原因，可只重试失败项；结果可导出 CSV 供客服跟进。</p>
          </div>
        </div>
        {batches.length === 0 && <p className="cloud-center-empty">还没有补偿批次。</p>}
        {batches.map((b) => (
          <div className="cloud-list-row membership-incident-batch" key={b.id}>
            <div>
              <strong>
                #{b.id} · {b.batch_key}
                <span className="tag">{tierName(b.tier)} {durationText(b.months, b.days)}</span>
                <span className={"tag" + (b.status === "partial" ? " tag-warn" : b.status === "done" ? "" : " tag-warn")}>
                  {batchStatusLabel(b.status)}
                </span>
              </strong>
              <small>
                事件 #{b.incident_id} · {b.summary} · 成功 {b.stats.granted} / 失败 {b.stats.failed} / 待发 {b.stats.pending} · 已通知 {b.stats.notified} · 未读 {b.stats.unread}
                {b.created_by ? ` · 操作人 ${b.created_by}` : ""}
              </small>
              {b.reason && <small>内部原因：{b.reason}</small>}
              {b.public_note && <small>公开说明：{b.public_note}</small>}
            </div>
            <div className="membership-unmatched-actions">
              <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void openDetail(b.id)}>
                明细
              </button>
              {b.stats.pending > 0 && (
                <button
                  className="btn btn-primary btn-sm"
                  type="button"
                  disabled={!!busy}
                  onClick={() => {
                    // 先取明细，判断是否需要二次确认
                    void act("precheck-" + b.id, async () => {
                      try {
                        const d = await api.adminIncidentBatch(b.id);
                        if (d.needs_confirm) {
                          setConfirmRun(d);
                        } else {
                          await runBatch(b, false);
                        }
                      } catch (err) {
                        say({ kind: "error", text: String(err) });
                      }
                    });
                  }}
                >
                  发放批次
                </button>
              )}
              {b.stats.failed > 0 && (
                <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void retryBatch(b)}>
                  重试失败项
                </button>
              )}
              <button className="btn btn-ghost btn-sm" type="button" disabled={!!busy} onClick={() => void exportBatch(b)}>
                导出 CSV
              </button>
            </div>
            {b.stats.pending > 0 && (
              <small className="membership-daily-close-alert">
                {b.stats.total > 50 || (b.months > 0 ? b.months * 30 : b.days) * b.stats.total >= 1500 || ((b.months > 0 ? b.months * 30 : b.days) >= 30 && b.stats.total > 5)
                  ? "人数或时长达到二次确认阈值，点「发放批次」后会弹出确认。"
                  : "点「发放批次」即开始发放；批次按租户幂等，不会重复加时长。"}
              </small>
            )}
          </div>
        ))}

        {detail && (
          <div className="cloud-admin-subsection" aria-label="补偿批次明细">
            <h3>
              批次明细 #{detail.id} · {detail.batch_key}
              <button className="btn btn-ghost btn-sm" type="button" onClick={() => { setDetail(null); setDetailId(null); }}>
                收起
              </button>
            </h3>
            <p className="membership-admin-note">
              成功 {detail.stats.granted} / 失败 {detail.stats.failed} / 待发 {detail.stats.pending} · 已通知 {detail.stats.notified} · 未读 {detail.stats.unread}
              {detail.needs_confirm ? " · 本次发放需二次确认" : ""}
            </p>
            <div className="membership-table-wrap">
              <table className="membership-table">
                <thead>
                  <tr><th>用户</th><th>受影响档位</th><th>补偿结果</th><th>失败原因</th><th>有效期</th><th>通知</th></tr>
                </thead>
                <tbody>
                  {detail.recipients.map((r) => (
                    <tr key={r.id} className="membership-incident-recipient">
                      <td>#{r.tenant_id} {r.email}</td>
                      <td>{tierName(r.affected_tier)}</td>
                      <td>{r.status === "granted" ? "已发放" : r.status === "failed" ? `失败（第 ${r.attempts} 次）` : "待发放"}</td>
                      <td>{r.error || "—"}</td>
                      <td>{r.ends_at > 0 ? `至 ${fmtDateTime(r.ends_at)}` : "—"}</td>
                      <td>{r.notified_at > 0 ? (r.unread ? "已通知 · 未读" : "已通知 · 已读") : "未通知"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </div>

      <div className="panel cloud-list cloud-admin-panel" hidden={tab !== "single"}>
        <div className="cloud-admin-panel-head">
          <div>
            <p className="cloud-admin-eyebrow">单用户手工补偿</p>
            <h2>按实际影响补偿</h2>
            <p>用于单个用户凭据、设备或任务异常（建议 1～3 天）。必须填写原因，并关联故障事件或填写客服工单号；同一用户同事件同工单只发放一次。</p>
          </div>
        </div>
        <form className="cloud-admin-form" onSubmit={(e) => void manualCompensate(e)} aria-label="单用户补偿">
          <label>
            用户编号（可输入邮箱搜索）
            <input value={manualId} onChange={(e) => setManualId(e.target.value)} list="incident-members" placeholder="如 12" aria-label="手工补偿用户 ID" />
            <datalist id="incident-members">
              {members.map((m) => (
                <option key={m.id} value={String(m.id)}>{m.email}</option>
              ))}
            </datalist>
          </label>
          <label>
            档位
            <select value={manualTier} onChange={(e) => setManualTier(e.target.value)} aria-label="手工补偿档位">
              {PAID_TIERS.map((t) => (
                <option key={t} value={t}>{tierName(t)}</option>
              ))}
            </select>
          </label>
          <label>
            时长
            <select value={manualPeriod} onChange={(e) => setManualPeriod(e.target.value)} aria-label="手工补偿时长">
              {[1, 2, 3, 7, 15, 30].map((d) => (
                <option key={"d" + d} value={"d:" + d}>{d} 天</option>
              ))}
              {[1, 2, 3].map((m) => (
                <option key={"m" + m} value={"m:" + m}>{m} 个月</option>
              ))}
            </select>
          </label>
          <label>
            原因（必填）
            <input value={manualReason} onChange={(e) => setManualReason(e.target.value)} placeholder="如 凭据同步失败 2 天" aria-label="手工补偿原因" />
          </label>
          <label>
            客服工单号（未选事件时必填）
            <input value={manualTicket} onChange={(e) => setManualTicket(e.target.value)} placeholder="如 T-2026-001" aria-label="客服工单号" />
          </label>
          <label>
            公开说明（选填）
            <input value={manualPublic} onChange={(e) => setManualPublic(e.target.value)} placeholder="会出现在通知里" aria-label="手工补偿公开说明" />
          </label>
          <button className="btn btn-sm" type="submit" disabled={!!busy}>
            {busy === "manual" ? "发放中…" : "确认手工补偿"}
          </button>
        </form>
        <p className="membership-admin-note">
          {current ? `当前关联事件：#${current.id} ${current.title}` : "未选择故障事件：将要求填写客服工单号。"}
          {" "}普通账号 {members.length} 位可补偿（管理员与测试账号不参与）。
        </p>
      </div>

      {confirmRun && (
        <ConfirmDialog
          title="确认发放大范围补偿？"
          confirmLabel="确认发放"
          busy={!!busy}
          onCancel={() => setConfirmRun(null)}
          onConfirm={() => {
            const b = batches.find((x) => x.id === confirmRun.id);
            if (b) void runBatch(b, true);
          }}
        >
          <p>
            批次 #{confirmRun.id}（{confirmRun.batch_key}）：{tierName(confirmRun.tier)} {durationText(confirmRun.months, confirmRun.days)}，
            共 {confirmRun.stats.total} 人（{confirmRun.summary}）。确认后将立即为名单内用户加时长并发通知；同一批次不会重复发放，失败项可单独重试。
          </p>
        </ConfirmDialog>
      )}

      {detailId !== null && !detail && busy === "detail-" + detailId && (
        <p className="cloud-center-empty">正在读取批次明细…</p>
      )}
      {detailId === null && (
        <p className="cloud-admin-hint">
          <CloudOff size={14} aria-hidden="true" /> 补偿记录只追加，不删除已发放流水；用户可在云端中心「通知」里看到补偿详情。
        </p>
      )}
    </section>
  );
}
