import { act } from "react";
import { describe, expect, it } from "vitest";
import type { AdminBillingOrder, BillingOrder, CloudAdminOverview, MembershipPlan, MembershipStatus } from "../api";
import {
  answer,
  argsOf,
  backend,
  calls,
  cloudState,
  host,
  input,
  mocks,
  mount,
  press,
  setupAppTest,
  settle,
  type,
} from "./harness";

setupAppTest();

function plans(): MembershipPlan[] {
  return [
    {
      tier: "free", name: "Free", subtitle: "免费版", monthly_price_cents: 0,
      max_tasks: 1, max_accounts: 3, max_devices: 1, daily_runs: 30, log_retention_days: 7,
      webhook: false, batch_create: false, support_hours: 0, sort_order: 0, periods: [],
    },
    {
      tier: "starter", name: "Starter", subtitle: "轻享版", monthly_price_cents: 990,
      max_tasks: 5, max_accounts: 10, max_devices: 2, daily_runs: 100, log_retention_days: 14,
      webhook: false, batch_create: false, support_hours: 24, sort_order: 1,
      periods: [{ months: 1, price_cents: 990, first_price_cents: 690 }],
    },
    {
      tier: "plus", name: "Plus", subtitle: "个人版", monthly_price_cents: 1990,
      max_tasks: 15, max_accounts: 30, max_devices: 4, daily_runs: 300, log_retention_days: 30,
      webhook: true, batch_create: true, support_hours: 12, sort_order: 2,
      periods: [
        { months: 1, price_cents: 1990, first_price_cents: 1290 },
        { months: 3, price_cents: 5670, first_price_cents: null },
      ],
    },
  ];
}

function status(over: Partial<MembershipStatus> = {}): MembershipStatus {
  return {
    tier: "free",
    name: "Free",
    subtitle: "免费版",
    status: "active",
    current_period_end: null,
    subscription_tier: null,
    subscription_source: null,
    subscription_source_ref: null,
    first_purchase_used: false,
    auto_renew: false,
    membership_enabled: true,
    alipay_qr: "data:image/png;base64,AAAA",
    entitlements: {
      cloud_tasks: 1, cloud_accounts: 3, devices: 1, daily_cloud_runs: 30,
      log_retention_days: 7, webhook: false, batch_create: false, support_hours: 0,
    },
    usage: {
      cloud_tasks: 0,
      cloud_accounts: 0,
      devices: 1,
      daily_cloud_runs: { used: 4, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 },
    },
    ...over,
  };
}

function order(over: Partial<BillingOrder> = {}): BillingOrder {
  const now = Math.floor(Date.now() / 1000);
  return {
    order_no: "TB000001",
    tier: "plus",
    tier_name: "Plus",
    tier_subtitle: "个人版",
    months: 1,
    channel: "alipay",
    list_price_cents: 1990,
    pay_cents: 1997,
    price_kind: "first",
    status: "pending",
    created_at: now,
    expires_at: now + 900,
    paid_at: null,
    remaining_seconds: 900,
    ...over,
  };
}

function adminOrder(over: Partial<AdminBillingOrder> = {}): AdminBillingOrder {
  const base = order();
  return {
    order_no: base.order_no,
    tenant_id: 2,
    email: "lin@example.com",
    tier: base.tier,
    tier_name: base.tier_name,
    tier_subtitle: base.tier_subtitle,
    months: base.months,
    list_price_cents: base.list_price_cents,
    pay_cents: base.pay_cents,
    price_kind: base.price_kind,
    status: base.status,
    pay_trade_no: "",
    created_at: base.created_at,
    paid_at: base.paid_at,
    ...over,
  };
}

async function openCloud() {
  await mount();
  const entry = host.querySelector<HTMLButtonElement>(".cloud-entry");
  expect(entry).not.toBeNull();
  await press(entry, "云端");
}

function loggedIn(extra: { unread?: number; membership?: MembershipStatus | null } = {}) {
  backend.cloud = cloudState({
    logged_in: true,
    paired: true,
    account_email: "lin@example.com",
    device_id: 1,
  });
  backend.cloudDashboard = {
    email: "lin@example.com",
    is_admin: false,
    admin_api: true,
    tasks: [],
    devices: [],
    runs: [],
    jobs: [],
    membership: extra.membership === undefined ? status() : extra.membership,
    unread_notices: extra.unread ?? 0,
  };
}

async function clickIn(root: ParentNode, text: string) {
  const button = [...root.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.textContent?.trim() === text,
  );
  expect(button, `找不到按钮：${text}`).toBeDefined();
  await press(button, text);
}

describe("会员中心（云端中心概览）", () => {
  it("展示会员卡、额度用量与套餐比较，首购价只对月付显示", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status({
      usage: {
        cloud_tasks: 1,
        cloud_accounts: 2,
        devices: 1,
        daily_cloud_runs: { used: 25, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 },
      },
    });
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const page = host.querySelector("#view-cloud")!;
    expect(page.querySelector('[aria-label="当前会员"]')).not.toBeNull();
    expect(page.textContent).toContain("Free");
    expect(page.textContent).toContain("云端任务");
    // 用量 25/30 ≥ 80% 时显示提示
    expect(page.textContent).toContain("今日执行额度已用 80% 以上");
    // 展开套餐比较
    await clickIn(page, "升级会员");
    expect(page.textContent).toContain("选择套餐");
    expect(page.textContent).toContain("¥12.9");
    expect(page.textContent).toContain("首购特价");
    // 切到季付：不再显示首购价
    await clickIn(page, "季付 · 95 折");
    expect(page.textContent).toContain("约 ¥18.9 / 月");
    expect(page.textContent).not.toContain("首购特价 · 首单月付");
  });

  it("下单后展示支付弹窗，查询到账后刷新会员状态", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "升级会员");
    await clickIn(host.querySelector("#view-cloud")!, "订阅 Plus");
    expect(calls("create_membership_order")).toHaveLength(1);
    expect(argsOf("create_membership_order").tier).toBe("plus");
    expect(argsOf("create_membership_order").months).toBe(1);
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.textContent).toContain("扫码支付");
    expect(dialog.textContent).toContain("¥12.97");
    expect(dialog.querySelector('img[alt="支付宝收款码"]')).not.toBeNull();
    // 付款后点「我已完成付款」：服务端返回 paid → 弹窗关闭并重新拉取会员状态
    backend.membershipOrderStatus = "paid";
    const before = calls("get_membership_status").length;
    await clickIn(dialog, "我已完成付款");
    expect(host.querySelector('dialog[open]')).toBeNull();
    expect(calls("get_membership_status").length).toBeGreaterThan(before);
  });

  it("未配置收款码时支付弹窗给出明确占位说明", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status({ alipay_qr: null });
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "升级会员");
    await clickIn(host.querySelector("#view-cloud")!, "订阅 Plus");
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.querySelector(".membership-qr-missing")).not.toBeNull();
    expect(dialog.textContent).toContain("云端尚未配置收款码图片");
  });

  it("兑换码先预览再确认，确认后提示到账并刷新", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "兑换会员码");
    const dialog = host.querySelector('dialog[open]')!;
    await type(input('dialog[open] input'), "ab12cd34");
    await clickIn(dialog, "预览");
    expect(calls("preview_redeem_code")).toHaveLength(1);
    expect(argsOf("preview_redeem_code").code).toBe("AB12CD34");
    // 预览不消耗：此时还没调兑换接口
    expect(calls("redeem_membership_code")).toHaveLength(0);
    expect(dialog.textContent).toContain("增加时长");
    expect(dialog.textContent).toContain("1 个月");
    const before = calls("get_membership_status").length;
    await clickIn(dialog, "确认兑换");
    expect(calls("redeem_membership_code")).toHaveLength(1);
    expect(host.querySelector('dialog[open]')).toBeNull();
    expect(calls("get_membership_status").length).toBeGreaterThan(before);
  });

  it("未读通知横幅与通知记录：全部标为已读会清空未读", async () => {
    loggedIn({ unread: 1 });
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = {
      notices: [
        {
          id: 1,
          kind: "membership",
          title: "已为你开通 Plus（个人版）",
          body: "有效期至 2027-01-15，到期后按 Free 执行。",
          created_at: 1_700_000_000,
          read_at: null,
        },
      ],
      unread: 1,
    };
    await openCloud();
    // 顶栏未读角标
    expect(host.querySelector(".cloud-entry .membership-unread")?.textContent).toBe("1");
    expect(host.querySelector("#view-cloud")?.textContent).toContain("已为你开通 Plus");
    await clickIn(host.querySelector("#view-cloud")!, "全部通知");
    const dialog = host.querySelector('dialog[open]')!;
    await clickIn(dialog, "全部标为已读");
    expect(calls("mark_all_membership_notices_read")).toHaveLength(1);
    expect(host.querySelector('dialog[open]')).toBeNull();
    expect(host.querySelector("#view-cloud")?.textContent).not.toContain("未读）");
    expect(host.querySelector(".cloud-entry .membership-unread")).toBeNull();
  });

  it("会员到期前 7 天内显示到期提醒", async () => {
    const soon = Math.floor(Date.now() / 1000) + 3 * 86_400;
    loggedIn({
      membership: status({
        tier: "plus",
        name: "Plus",
        subtitle: "个人版",
        current_period_end: soon,
        subscription_tier: "plus",
        subscription_source: "purchase",
      }),
    });
    backend.membershipPlans = plans();
    backend.membershipStatus = status({
      tier: "plus",
      name: "Plus",
      subtitle: "个人版",
      current_period_end: soon,
      subscription_tier: "plus",
      subscription_source: "purchase",
    });
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const page = host.querySelector("#view-cloud")!.textContent ?? "";
    expect(page).toContain("天后到期");
    expect(page).toContain("生效中");
  });

  it("旧服务端没有 membership 字段时不渲染会员中心，也不发会员请求", async () => {
    loggedIn({ membership: null });
    await openCloud();
    const page = host.querySelector("#view-cloud")!;
    expect(page.textContent).not.toContain("当前会员");
    expect(page.textContent).toContain("近期异常");
    expect(calls("get_membership_plans")).toHaveLength(0);
    expect(calls("get_membership_status")).toHaveLength(0);
  });
});

describe("管理端会员运营分区", () => {
  function adminOverview(over: Partial<CloudAdminOverview> = {}): CloudAdminOverview {
    return {
      registration: "invite",
      smtp_configured: false,
      key_version: 1,
      membership_enabled: false,
      tenants: [
        { id: 1, email: "admin@example.com", is_admin: true, status: "active", created_at: 1_700_000_000, plan: "free", tier: "free" },
        { id: 2, email: "lin@example.com", is_admin: false, status: "active", created_at: 1_700_000_100, plan: "plus", tier: "plus", current_period_end: 1_800_000_000 },
        { id: 3, email: "qiao@example.com", is_admin: false, status: "active", created_at: 1_700_000_200, plan: "legacy_pro", tier: "legacy_pro" },
      ],
      sites: [],
      audit: [],
      business: {
        active_paid: 2, legacy: 1, new_paid_30d: 1, paid_30d_cents: 19200, refunds_30d_cents: 0,
        refunds_30d: 0, expiring_7d: 1, unmatched_pending: 1, paid_subs: 1,
        plan_counts: [{ tier: "free", list_price_cents: 0, pay_cents: 0, price_kind: "regular", status: "pending", created_at: 0, expires_at: 0, paid_at: null, remaining_seconds: 0 }].map((x) => ({ tier: (x as unknown as { tier: string }).tier, count: 2 })),
        window_days: 30,
      },
      launch_gift: { batch_key: "launch_gift_2026", cutoff: null, granted: 0, failed: 0, last_at: null },
      ...over,
    };
  }

  async function openAdmin(over: Partial<CloudAdminOverview> = {}) {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = {
      email: "admin@example.com", is_admin: true, admin_api: true, membership: status(), tasks: [], devices: [], runs: [], jobs: [],
    };
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.cloudAdmin = adminOverview(over);
    await openCloud();
    const tab = host.querySelector<HTMLButtonElement>("#cloud-tab-admin");
    await press(tab, "管理");
  }

  async function section(label: string) {
    const button = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin-nav button")].find(
      (b) => b.textContent?.trim().startsWith(label),
    );
    expect(button, `管理导航里找不到分区：${label}`).toBeDefined();
    await press(button, label);
  }

  it("运营概览显示商业 KPI 与首发批次状态", async () => {
    await openAdmin({ launch_gift: { batch_key: "launch_gift_2026", cutoff: 1_700_000_000, granted: 12, failed: 0, last_at: 1_700_001_000 } });
    const text = host.querySelector(".cloud-admin")!.textContent ?? "";
    expect(text).toContain("商业概览");
    expect(text).toContain("¥192");
    expect(text).toContain("launch_gift_2026");
    expect(text).toContain("已发放 12 人");
  });

  it("会员管理分区：租户档位、预览首发名单并确认发放", async () => {
    await openAdmin();
    await section("会员管理");
    let text = host.querySelector("#cloud-admin-membership")!.textContent ?? "";
    expect(text).toContain("会员管理");
    expect(text).toContain("发放批次");
    expect(text).toContain("qiao@example.com");
    expect(text).toContain("Legacy Pro");
    await clickIn(host.querySelector("#cloud-admin-membership")!, "预览名单");
    expect(calls("admin_run_launch_gift")).toHaveLength(1);
    expect(argsOf("admin_run_launch_gift").dryRun).toBe(true);
    text = host.querySelector("#cloud-admin-membership")!.textContent ?? "";
    expect(text).toContain("符合条件 2 人");
    await clickIn(host.querySelector("#cloud-admin-membership")!, "确认发放 1 个月 Plus");
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.textContent).toContain("发放老用户首发赠送");
    await clickIn(dialog, "确认发放");
    expect(calls("admin_run_launch_gift")).toHaveLength(2);
    expect(argsOf("admin_run_launch_gift", 1).dryRun).toBe(false);
  });

  it("平台设置里可以打开会员开关", async () => {
    await openAdmin();
    await section("平台设置");
    await clickIn(host.querySelector("#cloud-admin-platform")!, "开启会员开关");
    expect(calls("admin_set_membership_enabled")).toHaveLength(1);
    expect(argsOf("admin_set_membership_enabled").enabled).toBe(true);
    expect(backend.cloudAdmin?.membership_enabled).toBe(true);
  });

  it("订单与对账：展示待认领流水与订单，关联必须填原因", async () => {
    backend.adminOrders = [
      adminOrder({ order_no: "TB000777", status: "paid" }),
    ];
    backend.adminUnmatched = [
      {
        id: 9, trade_no: "2026121922001456151613130999", amount_cents: 1997, trans_dt: "2026-12-19 21:48:12",
        other_account: "**辰", type_tag: "收入", reason: "金额不符", status: "pending",
        linked_order_no: null, note: "", created_at: 1_700_000_600,
      },
    ];
    await openAdmin();
    await section("订单与对账");
    let text = host.querySelector("#cloud-admin-orders")!.textContent ?? "";
    expect(text).toContain("待认领流水");
    expect(text).toContain("2026121922001456151613130999");
    expect(text).toContain("TB000777");
    expect(text).toContain("已支付");
    // 关联不填原因 → 本地拦截，不发请求
    const linkInput = host.querySelector<HTMLInputElement>('input[aria-label="流水 2026121922001456151613130999 关联订单号"]')!;
    await type(linkInput, "tb000777");
    await clickIn(host.querySelector("#cloud-admin-orders")!, "关联订单");
    expect(calls("admin_link_unmatched")).toHaveLength(0);
    const noteInput = host.querySelector<HTMLInputElement>('input[aria-label="流水 2026121922001456151613130999 处理原因"]')!;
    await type(noteInput, "用户补单，金额一致");
    await clickIn(host.querySelector("#cloud-admin-orders")!, "关联订单");
    expect(calls("admin_link_unmatched")).toHaveLength(1);
    expect(argsOf("admin_link_unmatched").orderNo).toBe("TB000777");
    expect(argsOf("admin_link_unmatched").note).toBe("用户补单，金额一致");
  });

  it("登记退款弹出确认表单并提交金额、退款单号与原因", async () => {
    backend.adminOrders = [
      adminOrder({ order_no: "TB000888", status: "paid", pay_cents: 1997 }),
    ];
    backend.adminUnmatched = [];
    await openAdmin();
    await section("订单与对账");
    await clickIn(host.querySelector("#cloud-admin-orders")!, "登记退款");
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.textContent).toContain("TB000888");
    const fields = [...dialog.querySelectorAll<HTMLInputElement>("input")];
    // 默认金额是实付金额，改成超额会被拦截
    await type(fields[0], "99");
    await type(fields[2], "测试超额");
    await clickIn(dialog, "确认登记退款");
    expect(calls("admin_record_refund")).toHaveLength(0);
    await type(fields[0], "19.97");
    await type(fields[1], "ALI123");
    await clickIn(dialog, "确认登记退款");
    expect(calls("admin_record_refund")).toHaveLength(1);
    expect(argsOf("admin_record_refund").orderNo).toBe("TB000888");
    expect(argsOf("admin_record_refund").amountCents).toBe(1997);
    expect(argsOf("admin_record_refund").channelRefundNo).toBe("ALI123");
    expect(host.querySelector('dialog[open]')).toBeNull();
  });

  it("兑换码分区：生成后只展示一次原码，并列出历史兑换码可停用", async () => {
    backend.adminCodes = {
      codes: [
        { id: "abcd1234efgh", batch: "launch", tier: "plus", days: 0, months: 1, expires_at: 0, status: "unused", note: "活动", created_at: 1_700_000_000, used_at: null, used_by: null },
      ],
      summary: { unused: 1, used: 0, disabled: 0 },
    };
    await openAdmin();
    await section("兑换码与赠送");
    let text = host.querySelector("#cloud-admin-codes")!.textContent ?? "";
    expect(text).toContain("生成兑换码");
    expect(text).toContain("abcd1234efgh");
    expect(text).toContain("未使用 1");
    const form = host.querySelector<HTMLFormElement>("#cloud-admin-codes form")!;
    const fields = [...form.querySelectorAll<HTMLInputElement>("input")];
    // 数量字段
    const countField = fields.find((f) => f.type === "number" && f.getAttribute("max") === "500")!;
    await type(countField, "3");
    await clickIn(form, "生成");
    expect(calls("admin_create_membership_codes")).toHaveLength(1);
    expect(argsOf("admin_create_membership_codes").count).toBe(3);
    expect(argsOf("admin_create_membership_codes").tier).toBe("plus");
    text = host.querySelector("#cloud-admin-codes")!.textContent ?? "";
    expect(text).toContain("刚生成的兑换码（只显示这一次）");
    expect(text).toContain("CODE000001");
    await clickIn(host.querySelector("#cloud-admin-codes")!, "停用");
    expect(calls("admin_disable_membership_code")).toHaveLength(1);
    expect(argsOf("admin_disable_membership_code").id).toBe("abcd1234efgh");
  });
});

// 保留未使用导入的引用，防止 mock 重置后被 eslint 判未用
void mocks;
void act;
void settle;
void answer;
