import { act } from "react";
import { describe, expect, it } from "vitest";
import type {
  CloudAdminOverview,
  MembershipPlan,
  MembershipStatus,
  ServiceIncident,
  ServiceIncidentBatch,
  ServiceIncidentBatchDetail,
  ServiceIncidentCandidates,
  ServiceIncidentOverview,
} from "../api";
import {
  answer,
  argsOf,
  backend,
  calls,
  cloudState,
  host,
  mocks,
  mount,
  press,
  setupAppTest,
  type,
} from "./harness";

setupAppTest();

function plans(): MembershipPlan[] {
  return [
    {
      tier: "free", name: "Free", subtitle: "免费版", monthly_price_cents: 0,
      max_tasks: 1, max_accounts: 3, max_devices: 1, daily_runs: 30, log_retention_days: 7,
      webhook: false, batch_create: false, ai_daily_limit: 30, sort_order: 0, periods: [],
    },
  ];
}

function status(): MembershipStatus {
  return {
    tier: "free", name: "Free", subtitle: "免费版", status: "free", current_period_end: null,
    subscription_tier: null, subscription_source: null, subscription_source_ref: null,
    first_purchase_used: false, auto_renew: false, membership_enabled: true,
    alipay_qr: null,
    entitlements: { cloud_tasks: 1, cloud_accounts: 3, devices: 1, daily_cloud_runs: 30, log_retention_days: 7, webhook: false, batch_create: false, ai_daily_limit: 30 },
    usage: { cloud_tasks: 0, cloud_accounts: 0, devices: 1, daily_cloud_runs: { used: 0, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 } },
  };
}

function adminOverview(): CloudAdminOverview {
  return {
    registration: "open",
    smtp_configured: false,
    key_version: 1,
    membership_enabled: true,
    tenants: [
      { id: 1, email: "admin@example.com", is_admin: true, status: "active", created_at: 1_700_000_000, plan: "free", tier: "free" },
      { id: 2, email: "paid@corp.example", is_admin: false, status: "active", created_at: 1_700_000_100, plan: "free", tier: "max" },
      { id: 3, email: "free@corp.example", is_admin: false, status: "active", created_at: 1_700_000_200, plan: "free", tier: "free" },
    ],
    sites: [],
    audit: [],
    business: {
      active_paid: 0, legacy: 0, new_paid_30d: 0, paid_30d_cents: 0, refunds_30d_cents: 0, refunds_30d: 0,
      expiring_7d: 0, unmatched_pending: 0, paid_subs: 0, plan_counts: [], window_days: 30,
    },
    launch_gift: { batch_key: "launch_gift_2026", cutoff: null, granted: 0, failed: 0, last_at: null },
  };
}

function incident(over: Partial<ServiceIncident> = {}): ServiceIncident {
  return {
    id: 4,
    title: "Step 同步服务中断",
    scope: "regional",
    started_at: 1_799_996_400,
    ended_at: 0,
    root_cause: "上游证书过期",
    recovery_note: "",
    owner: "值班",
    public_note: "",
    internal_note: "",
    status: "open",
    policy: "",
    created_by: "admin@example.com",
    created_at: 1_799_996_400,
    updated_at: 1_799_996_400,
    hint: "区域性/部分用户云端不可用：批量赠送 3～7 天 Starter",
    batch_count: 0,
    ...over,
  };
}

function batch(over: Partial<ServiceIncidentBatch> = {}): ServiceIncidentBatch {
  return {
    id: 9,
    incident_id: 4,
    batch_key: "incident:4:paid:9",
    tier: "starter",
    days: 7,
    months: 0,
    scope: "paid",
    public_note: "对受影响期间无法同步的用户补偿 7 天 Starter。",
    reason: "区域故障，按受影响时档位补偿",
    summary: "2 人 · 名单摘要 abcdef0123456789",
    policy_version: "v1",
    status: "open",
    created_by: "admin@example.com",
    created_at: 1_800_000_000,
    updated_at: 1_800_000_000,
    stats: { total: 2, granted: 0, failed: 0, pending: 2, notified: 0, unread: 0 },
    ...over,
  };
}

function batchDetail(over: Partial<ServiceIncidentBatchDetail> = {}): ServiceIncidentBatchDetail {
  const b = batch(over.id != null ? { id: over.id } : {});
  return {
    ...b,
    stats: { total: 2, granted: 0, failed: 0, pending: 2, notified: 0, unread: 0 },
    needs_confirm: false,
    incident: incident(),
    recipients: [
      {
        id: 1, tenant_id: 2, email: "paid@corp.example", affected_tier: "max", status: "pending",
        error: "", attempts: 0, starts_at: 0, ends_at: 0, notified_at: 0, read_at: null, unread: false,
      },
      {
        id: 2, tenant_id: 3, email: "free@corp.example", affected_tier: "free", status: "pending",
        error: "", attempts: 0, starts_at: 0, ends_at: 0, notified_at: 0, read_at: null, unread: false,
      },
    ],
    ...over,
  };
}

function candidates(): ServiceIncidentCandidates {
  return {
    window: { started_at: 1_799_996_400, ended_at: 1_800_003_600, device_pad_secs: 86400 },
    basis: ["failed_jobs", "runs", "devices"],
    total: 2,
    groups: [
      { tier: "max", tier_name: "Max", count: 1 },
      { tier: "starter", tier_name: "Starter", count: 1 },
    ],
    candidates: [
      { tenant_id: 2, email: "paid@corp.example", tier: "max", suggested_tier: "max", basis: "failed_jobs,runs", evidence: 3 },
      { tenant_id: 3, email: "free@corp.example", tier: "free", suggested_tier: "starter", basis: "devices", evidence: 1 },
    ],
    summary: "2 人 · 名单摘要 abcdef0123456789",
  };
}

async function openAdminIncidents(over: Partial<ServiceIncidentOverview> = { incidents: [incident()], batches: [] }) {
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
  backend.cloudDashboard = {
    email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
    membership: status(), unread_notices: 0,
  };
  backend.membershipPlans = plans();
  backend.membershipStatus = status();
  backend.membershipOrders = [];
  backend.membershipNotices = { notices: [], unread: 0 };
  backend.cloudAdmin = adminOverview();
  backend.incidents = {
    incidents: over.incidents ?? [incident()],
    batches: over.batches ?? [],
    scopes: over.scopes ?? [
      { id: "single", label: "单用户异常", hint: "单个用户凭据/设备/任务异常：修复后按实际影响赠送 1～3 天" },
      { id: "regional", label: "区域性 / 部分用户不可用", hint: "区域性/部分用户云端不可用：批量赠送 3～7 天 Starter" },
      { id: "global", label: "大面积不可用 / 核心任务中断", hint: "大面积不可用或核心任务长期中断：批量赠送 7～30 天原套餐等值会员" },
      { id: "severe", label: "严重事件（单独方案）", hint: "数据丢失、重复执行造成明显损失：单独建立补偿方案" },
    ],
  };
  await mount();
  const entry = host.querySelector<HTMLButtonElement>(".cloud-entry")!;
  await press(entry, "云端");
  await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
  const nav = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin-nav button")].find(
    (b) => b.textContent?.trim().startsWith("补偿管理"),
  );
  expect(nav, "管理导航里找不到分区：补偿管理").toBeDefined();
  await press(nav, "补偿管理");
  return host.querySelector("#cloud-admin-incidents")!;
}

async function clickIn(root: ParentNode, text: string) {
  const button = [...root.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.textContent?.trim() === text,
  );
  expect(button, `找不到按钮：${text}`).toBeDefined();
  await press(button, text);
}

describe("管理端补偿管理分区", () => {
  it("展示故障事件与补偿批次统计，可创建事件并标记恢复/关闭", async () => {
    const box = await openAdminIncidents();
    expect(box.textContent).toContain("故障事件与补偿");
    expect(box.textContent).toContain("Step 同步服务中断");
    expect(box.textContent).toContain("区域性 / 部分用户不可用");
    expect(box.textContent).toContain("处理中");
    // 空标题拦截
    await clickIn(box, "创建故障事件");
    expect(calls("admin_create_incident")).toHaveLength(0);
    expect(host.textContent).toContain("请填写故障事件标题");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="故障事件标题"]')!, "API 超时");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="故障负责人"]')!, "阿岩");
    await clickIn(box, "创建故障事件");
    expect(calls("admin_create_incident")).toHaveLength(1);
    expect(argsOf("admin_create_incident")).toMatchObject({ title: "API 超时", scope: "regional", owner: "阿岩" });
    expect(host.textContent).toContain("已创建故障事件 #5");
    // 创建后自动选中新事件
    expect(box.textContent).toContain("#5 · API 超时");
    // 标记恢复
    const fresh = [...box.querySelectorAll(".membership-incident")].find((el) => el.textContent?.includes("#5 · API 超时"))!;
    await clickIn(fresh, "标记已恢复");
    expect(calls("admin_update_incident")).toHaveLength(1);
    expect(argsOf("admin_update_incident")).toMatchObject({ id: 5, recoveryNote: "已恢复" });
    expect(box.textContent).toContain("已恢复");
  });

  it("预览候选名单并勾选，生成补偿批次后发放并展示明细", async () => {
    backend.incidentCandidates = candidates();
    const box = await openAdminIncidents();
    await clickIn(box, "生成候选名单");
    expect(calls("admin_incident_candidates")).toHaveLength(1);
    expect(argsOf("admin_incident_candidates")).toMatchObject({
      startedAt: 1_799_996_400,
      endedAt: 0,
      include: ["failed_jobs", "runs", "devices"],
      tenantIds: [],
    });
    expect(box.textContent).toContain("找到 2 位受影响用户");
    expect(box.textContent).toContain("#2 · paid@corp.example");
    expect(box.textContent).toContain("建议补 Max");
    expect(box.textContent).toContain("建议补 Starter");
    expect(box.textContent).toContain("失败作业、失败运行记录");
    // 取消勾选 free 用户
    await act(async () => {
      box.querySelector<HTMLInputElement>('input[aria-label="选中用户 free@corp.example"]')!.click();
    });
    // 未填公开说明 / 内部原因拦截
    await clickIn(box, "生成补偿批次");
    expect(calls("admin_create_incident_batch")).toHaveLength(0);
    expect(host.textContent).toContain("请填写给用户看的公开说明");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="补偿公开说明"]')!, "对受影响期间无法同步的用户补偿 30 天 Max。");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="补偿内部原因"]')!, "区域故障，按受影响时档位补偿");
    // 月数与天数同时填 → 拦截
    await type(box.querySelector<HTMLInputElement>('input[aria-label="补偿月数"]')!, "1");
    await clickIn(box, "生成补偿批次");
    expect(calls("admin_create_incident_batch")).toHaveLength(0);
    expect(host.textContent).toContain("时长只能选月数或天数其中一种");
    // 用 Max 用户建议的档位（Max + 30 天）
    await type(box.querySelector<HTMLInputElement>('input[aria-label="补偿月数"]')!, "0");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="补偿天数"]')!, "30");
    await act(async () => {
      box.querySelector<HTMLSelectElement>('select[aria-label="补偿档位"]')!.value = "max";
      box.querySelector<HTMLSelectElement>('select[aria-label="补偿档位"]')!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await clickIn(box, "生成补偿批次");
    expect(calls("admin_create_incident_batch")).toHaveLength(1);
    expect(argsOf("admin_create_incident_batch")).toMatchObject({
      incidentId: 4,
      tier: "max",
      days: 30,
      months: 0,
      scope: "d30",
      publicNote: "对受影响期间无法同步的用户补偿 30 天 Max。",
      reason: "区域故障，按受影响时档位补偿",
      tenantIds: [2],
    });
    expect(host.textContent).toContain("已生成补偿批次 incident:4:d30:1（Max 30 天，1 人）");
    // 批次列表出现，点发放批次 → 非二次确认直接发放
    const row = box.querySelector(".membership-incident-batch")!;
    expect(row.textContent).toContain("待发放");
    expect(row.textContent).toContain("成功 0 / 失败 0 / 待发 1");
    await clickIn(row, "发放批次");
    expect(calls("admin_run_incident_batch")).toHaveLength(1);
    expect(argsOf("admin_run_incident_batch")).toMatchObject({ id: 1, confirm: false });
    expect(host.textContent).toContain("批次 incident:4:d30:1 已处理：成功 1 人");
    // 明细展开（生成批次时已打开）
    expect(box.querySelector(".membership-incident-recipient")?.textContent).toContain("已发放");
  });

  it("大范围批次发放前需二次确认，失败项可重试，结果可导出", async () => {
    const detail = batchDetail({
      id: 9,
      needs_confirm: true,
      stats: { total: 2, granted: 0, failed: 0, pending: 2, notified: 0, unread: 0 },
    });
    backend.incidentDetail = { 9: detail };
    const box = await openAdminIncidents({
      incidents: [incident({ batch_count: 1 })],
      batches: [batch({ id: 9, stats: detail.stats })],
    });
    const row = box.querySelector(".membership-incident-batch")!;
    expect(row.textContent).toContain("待发放");
    await clickIn(row, "发放批次");
    // 先取明细判断需确认 → 弹确认框，未直接调用 run
    expect(calls("admin_run_incident_batch")).toHaveLength(0);
    const dialog = host.querySelector('[aria-label="确认发放大范围补偿？"]')!;
    expect(dialog).not.toBeNull();
    expect(dialog.textContent).toContain("incident:4:paid:9");
    expect(dialog.textContent).toContain("共 2 人");
    await press(dialog.querySelector<HTMLButtonElement>("button.btn-danger")!, "确认发放");
    expect(calls("admin_run_incident_batch")).toHaveLength(1);
    expect(argsOf("admin_run_incident_batch")).toMatchObject({ id: 9, confirm: true });
    expect(host.textContent).toContain("成功 2 人");
    // 失败项重试：把明细改成一个失败项
    backend.incidentDetail![9].recipients[0].status = "failed";
    backend.incidentDetail![9].recipients[0].error = "同一个来源重复发放";
    backend.incidentDetail![9].recipients[0].attempts = 1;
    backend.incidentDetail![9].stats.failed = 1;
    const b9 = backend.incidents!.batches[0];
    b9.status = "partial";
    b9.stats = { ...backend.incidentDetail![9].stats };
    // 刷新列表
    await clickIn(box, "刷新");
    const row2 = box.querySelector(".membership-incident-batch")!;
    expect(row2.textContent).toContain("部分失败");
    expect(row2.textContent).toContain("失败 1");
    await clickIn(row2, "重试失败项");
    expect(calls("admin_retry_incident_batch")).toHaveLength(1);
    expect(host.textContent).toContain("重试完成：成功 1 人、仍失败 0 人");
    // 导出 CSV
    await clickIn(box.querySelector(".membership-incident-batch")!, "导出 CSV");
    expect(calls("admin_export_incident_batch")).toHaveLength(1);
  });

  it("单用户手工补偿必须填原因并关联事件或工单，重复提交提示已发放", async () => {
    const box = await openAdminIncidents();
    // 未填用户 → 拦截
    await clickIn(box, "确认手工补偿");
    expect(calls("admin_compensate_user")).toHaveLength(0);
    expect(host.textContent).toContain("请填写有效的用户 ID");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="手工补偿用户 ID"]')!, "2");
    // 未填原因 → 拦截
    await clickIn(box, "确认手工补偿");
    expect(calls("admin_compensate_user")).toHaveLength(0);
    expect(host.textContent).toContain("单用户补偿必须填写原因");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="手工补偿原因"]')!, "凭据同步失败 2 天");
    // 没有选事件时（选中事件仍在）——先清掉选中事件不可行；改为填工单号也一并提交
    await type(box.querySelector<HTMLInputElement>('input[aria-label="客服工单号"]')!, "T-2026-001");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="手工补偿公开说明"]')!, "人工补偿说明");
    await act(async () => {
      box.querySelector<HTMLSelectElement>('select[aria-label="手工补偿档位"]')!.value = "max";
      box.querySelector<HTMLSelectElement>('select[aria-label="手工补偿档位"]')!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      box.querySelector<HTMLSelectElement>('select[aria-label="手工补偿时长"]')!.value = "m:1";
      box.querySelector<HTMLSelectElement>('select[aria-label="手工补偿时长"]')!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await clickIn(box, "确认手工补偿");
    expect(calls("admin_compensate_user")).toHaveLength(1);
    expect(argsOf("admin_compensate_user")).toMatchObject({
      tenantId: 2,
      tier: "max",
      days: 0,
      months: 1,
      reason: "凭据同步失败 2 天",
      incidentId: 4,
      ticket: "T-2026-001",
      publicNote: "人工补偿说明",
    });
    expect(host.textContent).toContain("已为账号 #2 手工补偿 Max 1 个月");
    // 再提交一次同一用户同事件同工单：提示已发放不重复
    await type(box.querySelector<HTMLInputElement>('input[aria-label="手工补偿用户 ID"]')!, "2");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="手工补偿原因"]')!, "凭据同步失败 2 天");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="客服工单号"]')!, "T-2026-001");
    await clickIn(box, "确认手工补偿");
    expect(calls("admin_compensate_user")).toHaveLength(2);
    expect(host.textContent).toContain("此前已发放");
  });
});

describe("用户侧补偿记录接口", () => {
  it("mock 返回补偿列表（会员中心后续展示用）", async () => {
    backend.myCompensations = [
      {
        batch_id: 3,
        batch_key: "incident:1:all:3",
        incident_title: "Step 同步服务中断",
        tier: "max",
        tier_name: "Max",
        days: 0,
        months: 1,
        ends_at: 1_800_604_800,
        notified_at: 1_800_000_000,
        unread: true,
      },
    ];
    const answerResult = await mocks.invoke("list_my_compensations", {});
    // 直接通过 harness 的 answer 验证 mock 形状
    const direct = await answer("list_my_compensations", {});
    expect((direct as { items: { tier_name: string }[] }).items[0].tier_name).toBe("Max");
    expect(answerResult).toBeDefined();
  });
});
