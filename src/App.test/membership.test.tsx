import { act } from "react";
import { getPet } from "../agent/petStore";
import { saveLocalPreferences } from "../agent/localPreferences";
import { describe, expect, it, vi } from "vitest";

// 窄窗降级只在 CSS 里（jsdom 不计算媒体查询），真实样式规则放到 scripts 下的源码守卫测试里断言；
// 这里只断言 DOM 上给窄窗用的结构。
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
  zepp,
  config,
} from "./harness";

setupAppTest();

function plans(): MembershipPlan[] {
  return [
    {
      tier: "free", name: "Free", subtitle: "免费版", monthly_price_cents: 0,
      max_tasks: 1, max_accounts: 3, max_devices: 1, daily_runs: 30, log_retention_days: 7,
      webhook: false, batch_create: false, ai_daily_limit: 30, sort_order: 0, periods: [],
    },
    {
      tier: "starter", name: "Starter", subtitle: "轻享版", monthly_price_cents: 990,
      max_tasks: 5, max_accounts: 10, max_devices: 2, daily_runs: 100, log_retention_days: 14,
      webhook: false, batch_create: false, ai_daily_limit: 80, sort_order: 1,
      periods: [{ months: 1, price_cents: 990, first_price_cents: 690 }],
    },
    {
      tier: "plus", name: "Plus", subtitle: "个人版", monthly_price_cents: 1990,
      max_tasks: 15, max_accounts: 30, max_devices: 4, daily_runs: 300, log_retention_days: 30,
      webhook: true, batch_create: true, ai_daily_limit: 200, sort_order: 2,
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
      log_retention_days: 7, webhook: false, batch_create: false, ai_daily_limit: 30,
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

/** 云端中心概览的会员摘要卡（只读）：会员操作统一从它的入口进会员中心页面 */
function summaryCard(): HTMLElement {
  const card = host.querySelector<HTMLElement>("#view-cloud [aria-label='会员摘要']");
  expect(card, "云端中心概览应有会员摘要卡").not.toBeNull();
  return card!;
}

function memberPage(): HTMLElement {
  const page = host.querySelector<HTMLElement>("#view-membership:not([hidden])");
  expect(page, "会员中心应在右侧显示").not.toBeNull();
  expect(host.querySelector('dialog[aria-label="会员中心"]')).toBeNull();
  return page!;
}

/** 当前最上层打开的原生弹框（会员中心页面里还会叠支付 / 兑换 / 通知 / 申诉弹框） */
function topDialog(): HTMLElement {
  const dialogs = [...host.querySelectorAll<HTMLElement>("dialog[open]")];
  expect(dialogs.length, "应至少有一个打开的弹框").toBeGreaterThan(0);
  return dialogs[dialogs.length - 1];
}

/** 从摘要卡点某个入口打开会员中心页面 */
async function openMembership(entry: string): Promise<HTMLElement> {
  await clickIn(summaryCard(), entry);
  return memberPage();
}

/** 点摘要卡的主按钮（Free：升级会员；生效中：续费 / 升级；历史档：查看套餐对比），落到套餐比较 */
async function openPlans(): Promise<HTMLElement> {
  const summary = summaryCard();
  const btn = [...summary.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
    /^(升级会员|续费 \/ 升级|查看套餐对比)$/.test(b.textContent?.trim() ?? ""),
  );
  expect(btn, "摘要卡应有一个主操作按钮").toBeDefined();
  await press(btn, btn!.textContent ?? "");
  return memberPage();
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

async function selectPlan(root: ParentNode, tier: string) {
  const plan = root.querySelector<HTMLButtonElement>(`.ma-levels button[data-tier="${tier}"]`);
  expect(plan, `找不到套餐卡：${tier}`).not.toBeNull();
  await press(plan, tier);
  expect(plan!.getAttribute("aria-pressed")).toBe("true");
  return root.querySelector<HTMLButtonElement>(".ma-summary .ma-main")!;
}

describe("会员中心（云端中心概览）", () => {
  it("体验到期后可确认切回本机云端任务，跳过本地任务", async () => {
    loggedIn({membership: status({trial:{state:"expired", days:7, tasks:3, accounts:3, runs:15, ai:10, ends_at:1}})});
    backend.config = config({ tasks: [{...zepp, cloud:true}, {...zepp, id:"local", cloud:false}] });
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    try {
      await openCloud();
      const panel = host.querySelector(".trial-strip")!;
      expect(panel.textContent).toContain("云端托管已暂停");
      await clickIn(panel, "全部切回本地");
      expect(calls("set_task_cloud")).toHaveLength(0);
      await clickIn(panel, "全部切回本地");
      expect(calls("set_task_cloud")).toHaveLength(1);
      expect(argsOf("set_task_cloud")).toEqual({id:zepp.id, enabled:false});
      expect(panel.textContent).not.toContain("全部切回本地");
    } finally { confirm.mockRestore(); }
  });
  it("概览与邀请复用悬浮舞台，关闭悬浮时保留横幅插画与聊天入口", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    await openCloud();
    const member = await openMembership("会员详情");
    const stage = host.querySelector(".shell-main > .pet-dock > .pet-stage");
    expect(stage).not.toBeNull();
    for (const tab of ["会员概览", "邀请有礼"]) {
      await clickIn(member, tab);
      expect(member.querySelector(".ma-art .ma-hands")).not.toBeNull();
      expect(host.querySelector(".pet-dock .pet-stage")).toBe(stage);
    }
    act(() => { saveLocalPreferences({ floatingPet: false }); });
    expect(host.querySelector(".pet-dock")).toBeNull();
    expect(member.querySelector(".ma-art img")).not.toBeNull();
    expect(host.querySelector(".sidebar-ai")).not.toBeNull();
  });

  it("展示会员卡、额度用量与套餐比较，首购价只对月付显示", async () => {
    const used = status({
      usage: {
        cloud_tasks: 1,
        cloud_accounts: 2,
        devices: 1,
        daily_cloud_runs: { used: 25, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 },
      },
    });
    loggedIn({ membership: used });
    backend.membershipPlans = plans();
    backend.membershipStatus = used;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const page = host.querySelector("#view-cloud")!;
    expect(page.querySelector('[aria-label="云端连接状态"] .cloud-account-identity strong')).not.toBeNull();
    expect(page.querySelector('[aria-label="云端连接状态"] .cloud-account-meta')?.textContent).toContain("最近同步");
    // 云端中心只留只读摘要卡：不再内嵌套餐比较 / 订单 / 推荐等会员操作区块
    const summary = summaryCard();
    expect(summary.textContent).toContain("Free");
    expect(summary.textContent).toContain("云端任务");
    // 用量 25/30 ≥ 80% 时显示提示
    expect(summary.textContent).toContain("今日执行额度已用 80% 以上");
    expect(page.querySelector('[aria-label="套餐比较"]')).toBeNull();
    expect(page.querySelector('[aria-label="额度用量"]')).toBeNull();
    // 点摘要卡主按钮：会员中心页面落在套餐比较
    const dialog = await openPlans();
    expect(dialog.textContent).toContain("选择套餐");
    expect(dialog.textContent).toContain("¥12.9");
    expect(dialog.textContent).toContain("首购特价");
    expect(dialog.querySelector('.ma-levels [aria-current="true"]')?.getAttribute("data-tier")).toBe("free");
    expect(dialog.querySelector('.ma-levels [aria-pressed="true"]')?.getAttribute("data-tier")).toBe("plus");
    expect(dialog.querySelector('.ma-summary')?.textContent).toContain("¥12.9");
    // 首购月付：档位卡与摘要条都带划线原价，摘要补折扣口径
    const plusCard = dialog.querySelector<HTMLElement>('.ma-levels button[data-tier="plus"]')!;
    expect(plusCard.querySelector("b")?.textContent).toBe("¥12.9");
    expect(plusCard.querySelector("del")?.textContent).toBe("原价 ¥19.9");
    expect(plusCard.querySelector("del")?.getAttribute("aria-label")).toBe("原价 ¥19.9");
    expect(dialog.querySelector<HTMLElement>('.ma-levels button[data-tier="starter"]')?.querySelector("del")?.textContent).toBe("原价 ¥9.9");
    expect(dialog.querySelector(".ma-summary strong")?.textContent).toContain("¥12.9");
    expect(dialog.querySelector(".ma-summary del")?.textContent).toBe("原价 ¥19.9");
    expect(dialog.querySelector(".ma-summary small")?.textContent).toContain("首购特价 · 省 ¥7 · 6.5 折");
    // 切到季付：不再显示首购价
    await clickIn(dialog, "季付 · 9.5 折");
    expect(dialog.textContent).toContain("约 ¥18.9 / 月");
    expect(dialog.textContent).not.toContain("首购特价");
    expect(dialog.querySelector(".ma-levels del")).toBeNull();
    expect(dialog.querySelector(".ma-summary del")).toBeNull();
  });

  it("会员卡展示注册赠礼来源与累计成果，通知记录里可查看补偿记录与有效期变化明细", async () => {
    const giftEnd = Math.floor(Date.now() / 1000) + 25 * 86_400;
    const withExtras = status({
      tier: "starter",
      name: "Starter",
      subtitle: "轻享版",
      status: "active",
      current_period_end: giftEnd,
      subscription_tier: "starter",
      subscription_source: "grant",
      subscription_source_ref: "register_gift_2026:2",
      achievements: { today_done: 3, total_success: 128, hosted_tasks: 2, streak_days: 9, timezone: "Asia/Shanghai" },
      register_gift: {
        granted: true,
        tier: "starter",
        tier_name: "Starter",
        tier_subtitle: "轻享版",
        months: 1,
        end_at: giftEnd,
        active: true,
      },
    });
    loggedIn({ membership: withExtras });
    backend.membershipPlans = plans();
    backend.membershipStatus = withExtras;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.membershipHistory = [
      { id: 7, kind: "grant", label: "新用户注册赠送", tier: "starter", tier_name: "Starter", days: 30, old_end_at: null, new_end_at: giftEnd, created_at: 1_700_000_000 },
      { id: 8, kind: "compensation", label: "故障补偿", tier: "plus", tier_name: "Plus", days: 30, old_end_at: giftEnd, new_end_at: giftEnd + 30 * 86_400, created_at: 1_700_001_000 },
    ];
    backend.myCompensations = [
      {
        batch_id: 4,
        batch_key: "incident:2:global:1",
        incident_title: "Step 同步服务中断",
        tier: "plus",
        tier_name: "Plus",
        days: 0,
        months: 1,
        ends_at: giftEnd + 30 * 86_400,
        notified_at: 1_700_001_000,
        unread: false,
      },
    ];
    await openCloud();
    // 摘要卡只显示档位与到期；细节（来源 / 累计成果 / 折叠区）在会员中心页面的会员卡里
    expect(summaryCard().textContent).toContain("Starter");
    expect(summaryCard().textContent).toContain("不自动扣款");
    const member = await openMembership("会员详情");
    const card = member.querySelector('[aria-label="当前会员"]')!;
    expect(card).not.toBeNull();
    // 注册赠礼来源与到期日
    expect(card.textContent).toContain("来源：新用户注册赠送");
    expect(card.textContent).toContain("注册赠送：已赠送 1 个月 Starter 会员（轻享版）");
    expect(card.textContent).toContain("不自动扣款");
    // 累计成果四项
    const ach = card.querySelector('[aria-label="累计成果"]')!;
    expect(ach.textContent).toContain("今日云端完成");
    expect(ach.textContent).toContain("累计成功");
    expect(ach.textContent).toContain("托管任务");
    expect(ach.textContent).toContain("连续正常运行");
    expect(ach.textContent).toContain("9 天");
    expect(ach.textContent).toContain("128");
    // 从页头查看补偿记录与有效期变化明细
    await clickIn(member, "通知记录");
    const dialog = topDialog();
    expect(dialog.getAttribute("aria-label")).toBe("通知记录");
    expect(dialog.textContent).toContain("补偿记录");
    expect(dialog.textContent).toContain("Step 同步服务中断");
    expect(dialog.textContent).toContain("1 个月 Plus");
    expect(dialog.textContent).toContain("有效期变化明细");
    expect(dialog.textContent).toContain("新用户注册赠送");
    expect(dialog.textContent).toContain("增加 30 天");
    expect(calls("get_membership_history")).toHaveLength(1);
    expect(calls("list_my_compensations")).toHaveLength(1);
  });

  it("旧服务端没有累计成果字段时不渲染累计成果区", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("会员详情");
    expect(member.querySelector('[aria-label="累计成果"]')).toBeNull();
    expect(member.textContent).not.toContain("注册赠送：");
  });

  it("下单后展示支付弹窗，查询到账后刷新会员状态", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    await clickIn(member, "订阅 Plus");
    expect(calls("create_membership_order")).toHaveLength(1);
    expect(argsOf("create_membership_order").tier).toBe("plus");
    expect(argsOf("create_membership_order").months).toBe(1);
    const dialog = topDialog();
    expect(dialog.getAttribute("aria-label")).toBe("订单支付");
    expect(dialog.textContent).toContain("扫码支付");
    expect(dialog.textContent).toContain("¥12.97");
    expect(dialog.querySelector('img[alt="支付宝收款码"]')).not.toBeNull();
    // 付款后点「我已完成付款」：服务端返回 paid → 支付弹窗关闭并重新拉取会员状态
    backend.membershipOrderStatus = "paid";
    const before = calls("get_membership_status").length;
    await clickIn(dialog, "我已完成付款");
    expect(host.querySelector('dialog[aria-label="订单支付"]')).toBeNull();
    expect(calls("get_membership_status").length).toBeGreaterThan(before);
  });

  it("未配置收款码时支付弹窗给出明确占位说明", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status({ alipay_qr: null });
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    await clickIn(member, "订阅 Plus");
    const dialog = topDialog();
    expect(dialog.querySelector(".membership-qr-missing")).not.toBeNull();
    expect(dialog.textContent).toContain("云端尚未配置收款码图片");
  });

  it("误付认领：扫描候选并认领后订单进入部分付款，展示待补差金额", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    const now = Math.floor(Date.now() / 1000);
    backend.membershipClaimCandidates = [
      {
        candidate_id: 101,
        amount_cents: 1000,
        trans_dt: "2026-12-20 10:00:00",
        paid_at: now - 30,
        other_account_masked: "pa***er",
      },
    ];
    await openCloud();
    const member = await openPlans();
    await clickIn(member, "订阅 Plus");
    const dialog = topDialog();
    await clickIn(dialog, "金额付错了？认领误付款");
    await settle();
    expect(dialog.textContent).toContain("认领误付流水");
    expect(dialog.textContent).toContain("¥10");
    expect(dialog.textContent).toContain("pa***er");
    // P3：候选不再返回完整交易号，需用户从支付宝账单填写完整交易号或后 8 位
    await type(dialog.querySelector('input[aria-label="支付宝交易号或后 8 位"]') as HTMLInputElement, "TXN123456789");
    await clickIn(dialog, "确认认领这笔付款");
    await settle();
    expect(calls("claim_membership_order_payment")).toHaveLength(1);
    expect(argsOf("claim_membership_order_payment").candidateId).toBe(101);
    expect(argsOf("claim_membership_order_payment").tradeNo).toBe("TXN123456789");
    expect(dialog.textContent).toContain("还需补差");
    expect(dialog.textContent).toContain("已认领 ¥10");
    // 首单应付 1297 分，认领 1000 分后补差 = 剩余 297 + 3 = 300 分
    expect(dialog.textContent).toContain("¥3");
    expect(dialog.textContent).not.toContain("订单已过期");
  });

  it("兑换码先预览再确认，确认后提示到账并刷新", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    await clickIn(summaryCard(), "兑换会员码");
    const dialog = topDialog();
    expect(dialog.getAttribute("aria-label")).toBe("兑换会员码");
    await type(input('dialog[open] input'), "ab12cd34");
    await clickIn(dialog, "预览");
    expect(calls("preview_redeem_code")).toHaveLength(1);
    expect(argsOf("preview_redeem_code").code).toBe("AB12CD34");
    expect(getPet().successCount).toBe(0);
    // 预览不消耗：此时还没调兑换接口
    expect(calls("redeem_membership_code")).toHaveLength(0);
    expect(dialog.textContent).toContain("增加时长");
    expect(dialog.textContent).toContain("1 个月");
    const before = calls("get_membership_status").length;
    await clickIn(dialog, "确认兑换");
    expect(calls("redeem_membership_code")).toHaveLength(1);
    expect(host.querySelector('dialog[aria-label="兑换会员码"]')).toBeNull();
    expect(calls("get_membership_status").length).toBeGreaterThan(before);
    expect(getPet().successCount).toBe(1);
  });

  it("在 Max 有效期内兑换 Plus 码：确认页显示待生效开始时间，会员卡显示待生效区间", async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    const maxEnd = nowSec + 20 * 86_400;
    const plusEnd = maxEnd + 31 * 86_400;
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = {
      ...status(),
      tier: "max",
      name: "Max",
      current_period_end: maxEnd,
      periods: [
        { tier: "max", tier_name: "Max", starts_at: nowSec - 86_400, ends_at: maxEnd, source: "purchase", pending: false },
        { tier: "plus", tier_name: "Plus", starts_at: maxEnd, ends_at: plusEnd, source: "code", pending: true },
      ],
    };
    backend.redeemPreview = {
      current_period_end: maxEnd,
      start_at: maxEnd,
      new_period_end: plusEnd,
      pending_periods: [{ tier: "plus", tier_name: "Plus", starts_at: maxEnd, ends_at: plusEnd, source: "code" }],
    };
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("会员详情");
    const card = member.querySelector('[aria-label="当前会员"]')!;
    expect(card.textContent).toContain("待生效区间");
    expect(card.textContent).toContain("Plus（");
    await clickIn(member, "兑换会员码");
    const dialog = topDialog();
    await type(input('dialog[open] input'), "pluscode1");
    await clickIn(dialog, "预览");
    expect(dialog.textContent).toContain("开始生效");
    expect(dialog.textContent).toContain("排队待生效");
    expect(dialog.textContent).toContain("待生效区间");
    expect(dialog.textContent).toContain("当前套餐到期前保持现有权益不变");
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
    // 顶栏未读角标与摘要卡上的未读提示
    expect(host.querySelector(".cloud-entry .membership-unread")?.textContent).toBe("1");
    expect(summaryCard().textContent).toContain("通知记录（1 未读）");
    await clickIn(summaryCard(), "通知记录（1 未读）");
    const dialog = topDialog();
    expect(dialog.getAttribute("aria-label")).toBe("通知记录");
    expect(dialog.textContent).toContain("已为你开通 Plus");
    await clickIn(dialog, "全部标为已读");
    expect(calls("mark_all_membership_notices_read")).toHaveLength(1);
    expect(host.querySelector('dialog[aria-label="通知记录"]')).toBeNull();
    expect(summaryCard().textContent).not.toContain("未读）");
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
    // 摘要卡给出到期提醒与影响的档位，详细选择保留项在会员中心页面里
    expect(summaryCard().querySelector(".membership-expiring")?.textContent).toContain("到期后回落到 Free（免费版）");
    const member = await openMembership("会员详情");
    expect(member.querySelector(".membership-expiring")?.textContent).toContain("尚未确认受影响的任务数");
  });

  it("到期前提醒显示受影响的任务数与账号数", async () => {
    const soon = Math.floor(Date.now() / 1000) + 3 * 86_400;
    const expiring = status({
      tier: "plus",
      name: "Plus",
      subtitle: "个人版",
      current_period_end: soon,
      subscription_tier: "plus",
      subscription_source: "purchase",
      usage: {
        cloud_tasks: 3,
        cloud_accounts: 4,
        devices: 1,
        daily_cloud_runs: { used: 4, limit: 200, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 },
      },
    });
    loggedIn({ membership: expiring });
    backend.membershipPlans = plans();
    backend.membershipStatus = expiring;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.membershipDowngrade = {
      tier: "plus",
      tier_name: "Plus（个人版）",
      limit_tasks: 15,
      cloud_tasks: 3,
      will_pause: 0,
      paused_now: 0,
      over_limit: false,
      current_period_end: soon,
      expiry_tier: "free",
      expiry_tier_name: "Free（免费版）",
      expiry_limit_tasks: 1,
      expiry_limit_accounts: 3,
      expiry_limit_runs: 30,
      expiry_will_pause: 2,
      expiry_accounts: 4,
      expiry_affected_accounts: 1,
      tasks: [],
    };
    await openCloud();
    const text = host.querySelector("#view-cloud")!.textContent ?? "";
    expect(text).toContain("到期后回落到 Free（免费版）");
    expect(text).toContain("3 个云端任务，将有 2 个超出上限");
    expect(text).toContain("4 个云端账号中有 1 个超出上限");
    // 未超出上限时不展示保留项卡片（摘要卡不展示，会员中心页面里也不展示）
    expect(text).not.toContain("到期后保留哪些云端任务？");
    const member = await openMembership("会员详情");
    expect(member.textContent).not.toContain("到期后保留哪些云端任务？");
  });

  it("会员权益被管理员暂停时会员中心显示原因说明", async () => {
    const until = Math.floor(Date.now() / 1000) + 20 * 86_400;
    const suspended = status({
      tier: "free",
      name: "Free",
      subtitle: "免费版",
      suspended: true,
      suspended_tier: "plus",
      suspended_until: until,
      suspended_note: "风控核查",
      register_gift: {
        granted: true, tier: "starter", tier_name: "Starter", tier_subtitle: "轻享版",
        months: 1, end_at: until, active: false, suspended: true,
      },
    });
    loggedIn({ membership: suspended });
    backend.membershipPlans = plans();
    backend.membershipStatus = suspended;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const text = host.querySelector("#view-cloud")!.textContent ?? "";
    expect(text).toContain("会员权益已被管理员暂停：风控核查");
    expect(text).toContain("恢复后继续生效");
    expect(text).toContain("暂停期间按 Free 档位执行");
    // 摘要卡徽标同步显示「已暂停」
    expect(summaryCard().textContent).toContain("已暂停");
    const member = await openMembership("会员详情");
    expect(member.textContent).toContain("会员权益已被管理员暂停：风控核查");
    const gift = member.querySelector(".membership-gift-source");
    expect(gift?.textContent).toContain("（已暂停）");
    expect(gift?.textContent).not.toContain("已结束");
  });

  it("会员到期降级后展示受影响任务并允许选择保留项", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.membershipDowngrade = {
      tier: "free",
      tier_name: "Free（免费版）",
      limit_tasks: 1,
      cloud_tasks: 3,
      will_pause: 2,
      paused_now: 2,
      over_limit: true,
      current_period_end: null,
      tasks: [
        { local_id: "t0", name: "午后步数同步", kind: "zepp-step", device_id: 1, device_name: "桌面电脑", enabled: true, keep: false, paused: false, kept: true },
        { local_id: "t1", name: "早安打卡", kind: "site-checkin", device_id: 1, device_name: "桌面电脑", enabled: true, keep: false, paused: true, kept: false },
        { local_id: "t2", name: "晚间签到", kind: "site-checkin", device_id: 1, device_name: "桌面电脑", enabled: true, keep: false, paused: true, kept: false },
      ],
    };
    await openCloud();
    // 摘要卡不再铺开保留项：显示「选择保留任务」入口，点进会员中心页面再选
    expect(host.querySelector("#view-cloud")!.textContent).not.toContain("到期后保留哪些云端任务？");
    const member = await openMembership("会员详情");
    const page = member;
    expect(page.textContent).toContain("到期后保留哪些云端任务？");
    expect(page.textContent).toContain("已暂停 2");
    expect(page.textContent).toContain("午后步数同步");
    // 勾选另一个任务：上限 1 个，需先取消已选中的
    const boxes = [...page.querySelectorAll<HTMLInputElement>(".membership-keep-list input[type=checkbox]")];
    expect(boxes).toHaveLength(3);
    expect(boxes[0].checked).toBe(true);
    expect(boxes[1].disabled).toBe(true);
    await act(async () => {
      boxes[0].click();
    });
    await settle();
    expect(boxes[0].checked).toBe(false);
    expect(boxes[1].disabled).toBe(false);
    await act(async () => {
      boxes[1].click();
    });
    await settle();
    await clickIn(page, "保存保留项（已选 1 / 1）");
    expect(calls("set_membership_keep")).toHaveLength(1);
    expect(argsOf("set_membership_keep").localIds).toEqual(["t1"]);
    expect(page.textContent).toContain("已保存保留项");
  });

  it("未超出上限时不展示降级保留项卡片", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.membershipDowngrade = {
      tier: "free",
      tier_name: "Free（免费版）",
      limit_tasks: 1,
      cloud_tasks: 1,
      will_pause: 0,
      paused_now: 0,
      over_limit: false,
      current_period_end: null,
      tasks: [
        { local_id: "t0", name: "午后步数同步", kind: "zepp-step", device_id: 1, device_name: "桌面电脑", enabled: true, keep: false, paused: false, kept: true },
      ],
    };
    await openCloud();
    expect(host.querySelector("#view-cloud")!.textContent).not.toContain("到期后保留哪些云端任务？");
  });

  it("会员到期后展示配置与凭据保留截止时间，超过 30 天提示保留期结束", async () => {
    const expired = Math.floor(Date.now() / 1000) - 3600;
    const keepUntil = expired + 30 * 86_400;
    const expiredStatus = status({
      tier: "free", name: "Free", subtitle: "免费版",
      current_period_end: expired, subscription_tier: null, subscription_source: null,
    });
    loggedIn({ membership: expiredStatus });
    backend.membershipPlans = plans();
    backend.membershipStatus = expiredStatus;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.membershipDowngrade = {
      tier: "free", tier_name: "Free（免费版）", limit_tasks: 1, cloud_tasks: 1,
      will_pause: 0, paused_now: 0, over_limit: false,
      current_period_end: null, expired_at: expired, keep_until: keepUntil, within_keep_window: true,
      tasks: [],
    };
    await openCloud();
    let text = host.querySelector("#view-cloud")!.textContent ?? "";
    expect(text).toContain("会员已到期");
    expect(text).toContain("配置与凭据保留至");
    expect(text).toContain("还剩 30 天");
    expect(text).toContain("续费即可恢复");
    // 已到期时摘要卡给出续费入口，点开落在会员中心套餐比较
    await clickIn(summaryCard(), "选择套餐续费");
    const member = memberPage();
    expect(member.querySelector('[aria-label="套餐比较"]')).not.toBeNull();
    await clickIn(member, "会员概览");
    expect(member.textContent).toContain("会员已到期");
  });

  it("会员到期超过 30 天后提示保留期已结束", async () => {
    const expired = Math.floor(Date.now() / 1000) - 31 * 86_400;
    const keepUntil = expired + 30 * 86_400;
    const expiredStatus = status({
      tier: "free", name: "Free", subtitle: "免费版",
      current_period_end: expired, subscription_tier: null, subscription_source: null,
    });
    loggedIn({ membership: expiredStatus });
    backend.membershipPlans = plans();
    backend.membershipStatus = expiredStatus;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.membershipDowngrade = {
      tier: "free", tier_name: "Free（免费版）", limit_tasks: 1, cloud_tasks: 1,
      will_pause: 0, paused_now: 0, over_limit: false,
      current_period_end: null, expired_at: expired, keep_until: keepUntil, within_keep_window: false,
      tasks: [],
    };
    await openCloud();
    const text = host.querySelector("#view-cloud")!.textContent ?? "";
    expect(text).toContain("会员已到期超过 30 天");
    expect(text).toContain("保留期已于");
    expect(text).toContain("超出 Free 上限的配置不再保留");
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

  it("Plus 会员卡展示每日 200 次云端 AI，权益详情里不再出现人工支持", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status({
      tier: "plus", name: "Plus", subtitle: "个人版", status: "active",
      current_period_end: Math.floor(Date.now() / 1000) + 20 * 86_400,
      entitlements: {
        cloud_tasks: 15, cloud_accounts: 20, devices: 3, daily_cloud_runs: 200,
        log_retention_days: 30, webhook: true, batch_create: true, ai_daily_limit: 200,
      },
    });
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    expect(summaryCard().textContent).not.toContain("云端 AI");
    const member = await openMembership("会员详情");
    expect(member.textContent).toContain("云端 AI：每日 200 次请求");
    expect(member.textContent).not.toContain("人工支持");
    const perk = [...member.querySelectorAll(".ma-perks > div")].find((d) => d.textContent?.includes("云端 AI 次数"));
    expect(perk?.textContent).toContain("200 次/日");
  });

  it("档位卡、摘要条与对比表都展示云端 AI 次数；旧云端没有该字段时全部隐藏", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    // 档位卡：每张卡直接标 AI 次数
    const cards = [...member.querySelectorAll<HTMLElement>(".ma-levels button")];
    expect(cards.map((card) => card.querySelector(".ma-ai")?.textContent)).toEqual([
      "AI 30 次/日",
      "AI 80 次/日",
      "AI 200 次/日",
    ]);
    // 摘要条：跟随所选档位
    const summary = member.querySelector(".ma-summary")!;
    expect(summary.textContent).toContain("含云端 AI 200 次/日");
    await selectPlan(member, "starter");
    expect(summary.textContent).toContain("含云端 AI 80 次/日");
    await selectPlan(member, "free");
    expect(summary.textContent).toContain("含云端 AI 30 次/日");
    // 对比表：云端 AI 行紧跟每日执行，单元格只写数字
    const table = member.querySelector(".ma-compare")!;
    expect(table.textContent).not.toContain("人工支持");
    const labels = [...table.querySelectorAll("tbody tr td:first-child")].map((td) => td.textContent);
    expect(labels.indexOf("云端 AI（次/日）")).toBe(labels.indexOf("每日执行") + 1);
    const row = [...table.querySelectorAll("tr")].find((tr) => tr.querySelector("td")?.textContent === "云端 AI（次/日）");
    expect(row, "对比表应有云端 AI 行").toBeDefined();
    expect([...row!.querySelectorAll("td")].slice(1).map((td) => td.textContent)).toEqual(["30", "80", "200"]);

    // 旧云端：套餐里没有 ai_daily_limit（也还是老的 support_hours 数据）→ 档位卡、摘要条、对比表都不出现
    backend.membershipPlans = plans().map(({ ai_daily_limit: _drop, ...rest }) => ({ ...rest, support_hours: 48 }));
    await openCloud();
    const oldMember = await openPlans();
    expect(oldMember.querySelector(".ma-ai")).toBeNull();
    expect(oldMember.querySelector(".ma-summary")!.textContent).not.toContain("云端 AI");
    expect(oldMember.querySelector(".ma-compare")!.textContent).not.toContain("云端 AI");
    expect(oldMember.querySelector(".ma-compare")!.textContent).not.toContain("人工支持");
  });

  it("额度达到上限：展示恢复时间与处理方式，并可去升级会员", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status({
      usage: {
        cloud_tasks: 1,
        cloud_accounts: 3,
        devices: 1,
        daily_cloud_runs: { used: 30, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 },
      },
    });
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    // 摘要卡只给一条「已达上限」提示与详情入口，不铺开完整文案
    const summary = summaryCard();
    const summaryWarn = summary.querySelector(".membership-usage-warn.is-full")?.textContent ?? "";
    expect(summaryWarn).toContain("已达上限");
    expect(summaryWarn).toContain("查看额度详情");
    // 点「查看额度详情」进会员中心 → 用量卡给出完整说明与「升级会员」
    await clickIn(summary.querySelector(".membership-usage-warn.is-full")!, "查看额度详情");
    const member = memberPage();
    const usage = member.querySelector('[aria-label="额度用量"]')!;
    const warn = usage.querySelector(".membership-usage-warn.is-full")?.textContent ?? "";
    expect(warn).toContain("已达上限");
    expect(warn).toContain("今日执行额度已用完");
    expect(warn).toContain("重置");
    expect(warn).toContain("云端任务已达上限（1/1）");
    expect(warn).toContain("可切回本地或删除不用的任务，或升级会员");
    // 已达到上限的项不再重复计入「80% 以上」温和提示
    expect(usage.querySelectorAll(".membership-usage-warn")).toHaveLength(1);
    // 点「升级会员」直接切到套餐比较
    await clickIn(usage.querySelector(".membership-usage-warn.is-full")!, "升级会员");
    expect(member.querySelector('[aria-label="套餐比较"]')).not.toBeNull();
    expect(member.textContent).toContain("选择套餐");
  });

  it("从任务卡超额引导进入套餐页，付款到账后回到原任务并提示", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }], tasks: [{ ...zepp }] });
    backend.cloud = cloudState({ paired: true, logged_in: true, account_email: "lin@example.com", device_id: 1 });
    backend.cloudQuota = {
      code: "cloud_task_limit_reached",
      error: "云端任务已达当前套餐上限（1 个）",
      used: 1,
      limit: 1,
      required_tier: "starter",
    };
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();
    await clickIn(host, "确认切换到云端");
    const quotaDialog = host.querySelector<HTMLElement>('dialog[aria-label="云端名额已满"]')!;
    expect(quotaDialog.textContent).toContain("云端任务名额已满");
    await clickIn(quotaDialog, "升级会员");
    expect(host.querySelector("#view-cloud")!.hasAttribute("hidden")).toBe(true);
    expect(host.querySelector("#view-plan")!.hasAttribute("hidden")).toBe(true);
    expect(host.querySelector('dialog[aria-label="云端名额已满"]')).toBeNull();
    const upgrade = memberPage();
    expect(upgrade.textContent).toContain("升级会员后，回到「刷步」继续设置云端执行");
    await settle();
    expect(upgrade.textContent).toContain("选择套餐");
    // 只有支付需要弹窗。
    await clickIn(upgrade, "订阅 Plus");
    backend.membershipOrderStatus = "paid";
    const pay = [...upgrade.querySelectorAll("dialog[open]")].find((d) => d.textContent?.includes("我已完成付款"))!;
    expect(pay).toBeDefined();
    await clickIn(pay, "我已完成付款");
    await settle();
    expect(host.querySelector('dialog[aria-label="会员中心"]')).toBeNull();
    expect(host.querySelector("#view-plan:not([hidden])")).not.toBeNull();
    const toast = host.querySelector(".toast")?.textContent ?? "";
    expect(toast).toContain("已回到「刷步」继续操作");
  });

  it("订单记录可申请退款：显示 7 天未使用资格，提交后显示处理中与申诉记录", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [order({ order_no: "TB000901", status: "paid", paid_at: Math.floor(Date.now() / 1000) - 3600 })];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("订单记录");
    const orders = member.querySelector(".membership-orders")!;
    expect(orders.textContent).toContain("申请退款");
    await clickIn(orders, "申请退款");
    const dialog = topDialog();
    expect(dialog.getAttribute("aria-label")).toBe("退款申请");
    expect(dialog.textContent).toContain("退款申请");
    expect(dialog.textContent).toContain("TB000901");
    // 资格预检结果展示
    expect(dialog.textContent).toContain("7 天内未使用，符合全额退款条件");
    await clickIn(dialog, "提交退款申请");
    expect(calls("submit_billing_appeal")).toHaveLength(1);
    expect(argsOf("submit_billing_appeal")).toMatchObject({ kind: "refund_request", orderNo: "TB000901" });
    expect(host.querySelector('dialog[aria-label="退款申请"]')).toBeNull();
    expect(host.textContent).toContain("退款申请已提交");
    // 申诉记录列表与订单上的处理中标记
    const appeals = member.querySelector(".membership-appeals")!;
    expect(appeals.textContent).toContain("我的申诉与退款申请");
    expect(appeals.textContent).toContain("待处理");
    expect(host.querySelector(".membership-orders")!.textContent).toContain("退款申请处理中");
  });

  it("已付款但未到账：至少填一项联系方式，提交后进入申诉记录", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("订单记录");
    await clickIn(member.querySelector(".membership-orders")!, "已付款但未到账？");
    let dialog = topDialog();
    expect(dialog.textContent).toContain("已付款但未到账");
    // 什么都不填 → 本地拦截
    await clickIn(dialog, "提交申诉");
    expect(calls("submit_billing_appeal")).toHaveLength(0);
    expect(dialog.textContent).toContain("请填写支付宝交易号或付款时间");
    const fields = [...dialog.querySelectorAll<HTMLInputElement>("input")];
    await type(fields[0], "2026122022001456151613130888");
    await type(fields[1], "2026-12-20 10:05");
    await clickIn(dialog, "提交申诉");
    expect(calls("submit_billing_appeal")).toHaveLength(1);
    expect(argsOf("submit_billing_appeal")).toMatchObject({
      kind: "not_credited",
      tradeNo: "2026122022001456151613130888",
      paidAt: "2026-12-20 10:05",
    });
    expect(host.textContent).toContain("已提交付款申诉");
    expect(host.querySelector(".membership-appeals")!.textContent).toContain("2026122022001456151613130888");
  });

  it("已支付订单可处理重复付款：填写交易号后转续费或申请退款", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    const paidAt = Math.floor(Date.now() / 1000) - 3600;
    backend.membershipOrders = [
      order({ order_no: "TB000902", status: "paid", paid_at: paidAt, pay_cents: 1297 }),
    ];
    backend.membershipNotices = { notices: [], unread: 0 };
    const now = Math.floor(Date.now() / 1000);
    backend.membershipClaimCandidates = [
      {
        candidate_id: 202,
        amount_cents: 1297,
        trans_dt: "2026-12-20 11:00:00",
        paid_at: now - 600,
        other_account_masked: "pa***er",
      },
    ];
    await openCloud();
    const member = await openMembership("订单记录");
    const orders = member.querySelector(".membership-orders")!;
    expect(orders.textContent).toContain("重复付款处理");
    await clickIn(orders, "重复付款处理");
    const dialog = topDialog();
    await clickIn(dialog, "重复付款了？转续费 / 申请退款");
    await settle();
    expect(dialog.textContent).toContain("处理重复付款");
    expect(dialog.textContent).toContain("¥12.97");
    const input = dialog.querySelector<HTMLInputElement>('input[aria-label="支付宝交易号或后 8 位"]')!;
    expect(input).not.toBeNull();
    // 未填交易号时按钮禁用，不发送请求
    const renewBtn = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("转为续费"),
    )!;
    expect(renewBtn.disabled).toBe(true);
    await type(input, "2026122022001456151613130777");
    await settle();
    const refundBtn = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("申请退款"),
    )!;
    expect(refundBtn.disabled).toBe(false);
    await clickIn(dialog, "转为续费");
    await settle();
    expect(calls("claim_membership_order_duplicate")).toHaveLength(1);
    expect(argsOf("claim_membership_order_duplicate")).toMatchObject({
      orderNo: "TB000902",
      candidateId: 202,
      tradeNo: "2026122022001456151613130777",
      action: "renew",
    });
    await settle();
    expect(host.textContent).toContain("会员权益已到账");
  });

  it("部分付款超时关闭后展示待退款状态与补差截止时间", async () => {
    loggedIn();
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    const now = Math.floor(Date.now() / 1000);
    backend.membershipOrders = [
      order({
        order_no: "TB000903",
        status: "closed_refund_due",
        paid_cents: 1000,
        pay_cents: 1297,
        remaining_cents: 0,
        claim_window_ends_at: now + 7 * 86_400,
      }),
      order({
        order_no: "TB000904",
        status: "partial",
        paid_cents: 1000,
        pay_cents: 1297,
        remaining_cents: 297,
        topup_cents: 300,
        topup_expires_at: now + 600,
        topup_remaining_seconds: 600,
        partial_deadline: now + 3600,
        partial_remaining_seconds: 3600,
        claim_window_ends_at: now + 7 * 86_400,
      }),
    ];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("订单记录");
    const orders = member.querySelector(".membership-orders")!;
    expect(orders.textContent).toContain("部分付款已关闭（待退款）");
    expect(orders.textContent).toContain("待退款 ¥10");
    // 补差中的订单展示补差截止倒计时
    await clickIn(orders, "查看 / 补差");
    const dialog = topDialog();
    expect(dialog.textContent).toContain("补差截止剩余");
    expect(dialog.textContent).toContain("还需补差");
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
    const tab = host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]');
    await press(tab, "管理");
  }

  async function section(label: string) {
    const button = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin-nav button")].find(
      (b) => b.textContent?.trim().startsWith(label),
    );
    expect(button, `管理导航里找不到分区：${label}`).toBeDefined();
    await press(button, label);
  }

  it("概览直达临期会员，用户列表带账号查询订单并保留筛选", async () => {
    const { tenants } = adminOverview();
    tenants[1].current_period_end = Math.floor(Date.now() / 1000) + 86400;
    await openAdmin({ tenants });
    await press(host.querySelector<HTMLButtonElement>(".admin-queue button:nth-of-type(2)"), "7 天内到期");
    expect(host.querySelector<HTMLSelectElement>('[aria-label="会员筛选"]')?.value).toBe("expiring");
    expect(host.querySelectorAll("#cloud-admin-membership .cloud-list-row")).toHaveLength(1);
    await section("用户与邀请");
    await type(host.querySelector<HTMLInputElement>('[aria-label="搜索用户"]')!, "lin@");
    await clickIn(host.querySelector(".admin-user")!, "订单");
    expect(argsOf("admin_list_billing_orders").query).toBe("lin@example.com");
    expect(host.querySelector<HTMLInputElement>('[aria-label="搜索订单"]')?.value).toBe("lin@example.com");
    await section("用户与邀请");
    expect(host.querySelector<HTMLInputElement>('[aria-label="搜索用户"]')?.value).toBe("lin@");
  });

  it("申诉接口失败不显示为空，订单仍能独立搜索并区分到账和应付", async () => {
    await openAdmin();
    backend.adminOrders = [adminOrder({ status: "partial", pay_cents: 1997, paid_cents: 600, pay_trade_no: "T-DEMO" })];
    mocks.invoke.mockImplementation((name, args) => name === "admin_list_billing_appeals" ? Promise.reject("未提供") : answer(name, args));
    await section("订单与对账");
    const panel = host.querySelector("#cloud-admin-orders")!;
    expect(panel.querySelector('[role="alert"]')?.textContent).toContain("申诉读取失败");
    expect(panel.textContent).not.toContain("没有待处理的申诉");
    expect(panel.textContent).toContain("到账 ¥6");
    expect(panel.textContent).toContain("应付 ¥19.97");
    expect(panel.textContent).toContain("T-DEMO");
    await type(panel.querySelector<HTMLInputElement>('[aria-label="搜索订单"]')!, "TB003");
    await clickIn(panel, "搜索");
    expect(argsOf("admin_list_billing_orders", 1).query).toBe("TB003");
    expect(calls("admin_list_billing_appeals")).toHaveLength(1);
    mocks.invoke.mockImplementation(answer);
    await clickIn(panel, "刷新");
    expect(panel.querySelector('[role="alert"]')).toBeNull();
  });

  it("运营概览显示商业 KPI 与首发批次状态", async () => {
    await openAdmin({ launch_gift: { batch_key: "launch_gift_2026", cutoff: 1_700_000_000, granted: 12, failed: 0, last_at: 1_700_001_000 } });
    const text = host.querySelector(".cloud-admin")!.textContent ?? "";
    expect(text).toContain("商业概览");
    expect(text).toContain("¥192");
    expect(text).toContain("launch_gift_2026");
    expect(text).toContain("已发放 12 人");
  });

  it("运营概览展示转化与续费、容量与未采集的成本项", async () => {
    const base = adminOverview();
    await openAdmin({
      business: {
        ...base.business!,
        conversion: { free_base: 10, paid_users: 2, rate_pct: 20 },
        renewal: { expired_users: 4, renewed_users: 1, churned_users: 3, rate_pct: 25, trend: [] },
        capacity: {
          runs_today: 12,
          runs_7d: 80,
          queued_jobs: 3,
          due_jobs: 1,
          oldest_due_seconds: 120,
          job_latency_avg_secs: 5.5,
          job_latency_max_secs: 20,
          finished_jobs_7d: 76,
          retry_jobs_7d: 4,
          retry_rate_pct: 5.26,
          plan_utilization_pct: 33.33,
          paid_tenants_with_limit: 2,
          site_saturation_pct: 40,
          busiest_site: "demo",
          storage_cost: "未采集",
          compute_cost: "未采集",
          uncollected: ["存储成本", "执行成本", "带宽成本"],
        },
      },
    });
    const text = host.querySelector(".cloud-admin")!.textContent ?? "";
    expect(text).toContain("转化与续费");
    expect(text).toContain("20%");
    expect(text).toContain("首次付费 2 / 窗口初免费普通账号 10");
    expect(text).toContain("到期续费 25%");
    expect(text).toContain("流失 3 人");
    expect(text).toContain("队列逾期 1 个、最久 120 秒");
    expect(text).toContain("存储成本 未采集");
    expect(text).toContain("执行成本 未采集");
    expect(text).toContain("demo 40%");
  });

  it("体验规则先预览，确认启用后显示实际转化与可编辑名额", async () => {
    await openAdmin({membership_enabled:true});
    const policy = {open:true, days:7, tasks:3, accounts:3, runs:15, ai:10, daily_slots:50};
    mocks.invoke.mockImplementation((name, args) => name === "admin_trial_policy" ? Promise.resolve({
      policy: args.policy ?? policy, enabled: !!args.policy, affected_users:2, affected_tasks:3,
      total:4, today:1, active:2, paid:1, transition:2, runs:3,
    }) : answer(name,args));
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    try {
      await section("会员管理");
      expect(calls("admin_trial_policy")).toHaveLength(0);
      await clickIn(host.querySelector("#cloud-admin-membership")!, "额度与设置");
      const panel = host.querySelector(".trial-admin")!;
      expect(panel.textContent).toContain("2 位免费用户、3 项任务");
      await type(panel.querySelector<HTMLInputElement>('input[name="daily_slots"]')!, "12");
      await clickIn(panel, "确认启用新策略");
      expect(calls("admin_trial_policy")).toHaveLength(1);
      await clickIn(panel, "确认启用新策略");
      expect(argsOf("admin_trial_policy",1).policy).toEqual({...policy, daily_slots:12});
      expect(panel.textContent).toContain("25.0%");
      expect(panel.textContent).toContain("体验设置已保存");
    } finally { confirm.mockRestore(); }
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

  it("会员管理可设置每日执行计量时区，无效时区被拒", async () => {
    await openAdmin({ usage_timezone: "Asia/Shanghai" });
    await section("会员管理");
    const panel = host.querySelector("#cloud-admin-membership")!;
    expect(panel.textContent).toContain("计量时区");
    expect(panel.textContent).toContain("Asia/Shanghai");
    const input = panel.querySelector<HTMLInputElement>('input[placeholder="Asia/Shanghai"]')!;
    await type(input, "Beijing");
    await clickIn(panel, "保存计量时区");
    expect(host.querySelector(".cloud-msg-error")?.textContent ?? "").toContain("时区名无效");
    expect(calls("admin_set_usage_timezone")).toHaveLength(1);
    expect(backend.cloudAdmin?.usage_timezone).toBe("Asia/Shanghai");
    await type(input, "America/New_York");
    await clickIn(panel, "保存计量时区");
    expect(calls("admin_set_usage_timezone")).toHaveLength(2);
    expect(argsOf("admin_set_usage_timezone", 1).timezone).toBe("America/New_York");
    expect(backend.cloudAdmin?.usage_timezone).toBe("America/New_York");
    expect(host.querySelector("#cloud-admin-membership")!.textContent).toContain("America/New_York");
  });

  it("会员管理展示权益计算观察模式的差异汇总与明细", async () => {
    await openAdmin();
    backend.adminShadowDiffs = {
      enabled: false,
      window_days: 14,
      from_day: "2026-12-07",
      summary: { tenants: 3, tighten_tenants: 2, records: 4 },
      diffs: [
        { day: "2026-12-20", scope: "cloud_tasks", old_limit: 10, new_limit: 1, tenants: 2, tightened: 2, loosened: 0 },
        { day: "2026-12-20", scope: "cloud_accounts", old_limit: 5, new_limit: 3, tenants: 1, tightened: 1, loosened: 0 },
      ],
    };
    await section("会员管理");
    const panel = host.querySelector("#membership-shadow-panel")!;
    expect(panel).not.toBeNull();
    const text = panel.textContent ?? "";
    expect(text).toContain("权益计算观察");
    expect(text).toContain("受影响账号 3 个");
    expect(text).toContain("会被收紧 2 个");
    expect(text).toContain("共 4 条差异记录");
    expect(text).toContain("会员开关当前关闭，实际配额保持旧口径");
    const table = panel.querySelector('table[aria-label="观察模式差异明细"]')!;
    expect(table.querySelectorAll("tbody tr")).toHaveLength(2);
    expect(table.textContent).toContain("云端任务数");
    expect(table.textContent).toContain("云端账号数");
    expect(table.textContent).toContain("10");
    expect(argsOf("admin_list_shadow_diffs").days).toBe(14);
    // 切换观察窗口重新请求
    const select = panel.querySelector<HTMLSelectElement>('select[aria-label="观察窗口"]')!;
    await act(async () => {
      select.value = "30";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(argsOf("admin_list_shadow_diffs", calls("admin_list_shadow_diffs").length - 1).days).toBe(30);
  });

  it("平台设置里可以打开会员开关", async () => {
    await openAdmin();
    await section("平台设置");
    await clickIn(host.querySelector("#cloud-admin-platform")!, "开启会员开关");
    expect(calls("admin_set_membership_enabled")).toHaveLength(1);
    expect(argsOf("admin_set_membership_enabled").enabled).toBe(true);
    expect(backend.cloudAdmin?.membership_enabled).toBe(true);
  });

  it("会员导航显示有效付费会员数，开关入口跳转到平台设置", async () => {
    await openAdmin();
    const nav = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin-nav button")];
    expect(nav.find((button) => button.textContent?.startsWith("用户与邀请"))?.textContent).toContain("2");
    expect(nav.find((button) => button.textContent?.startsWith("会员管理"))?.textContent).toContain("2");
    await section("会员管理");
    const panel = host.querySelector("#cloud-admin-membership")!;
    expect(panel.textContent).toContain("当前关闭");
    expect([...panel.querySelectorAll("button")].some((button) => button.textContent?.includes("前往平台设置管理"))).toBe(true);
    expect([...panel.querySelectorAll("button")].some((button) => /开启会员开关|关闭会员开关/.test(button.textContent ?? ""))).toBe(false);
    await clickIn(panel, "前往平台设置管理");
    expect(host.querySelector("#cloud-admin-platform")).not.toBeNull();
    expect(host.querySelector("#cloud-admin-platform")?.textContent).toContain("开启会员开关");
  });

  it("会员管理可暂停与恢复单个会员权益（必须填原因并二次确认）", async () => {
    await openAdmin();
    await section("会员管理");
    const findRow = () =>
      [...host.querySelectorAll("#cloud-admin-membership .cloud-list-row")].find((el) =>
        el.textContent?.includes("lin@example.com"),
      )!;
    await clickIn(findRow(), "暂停权益");
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.textContent).toContain("lin@example.com");
    expect(dialog.textContent).toContain("回落到 Free");
    // 不填原因：拦截，不发请求
    await clickIn(dialog, "确认暂停权益");
    expect(calls("admin_set_membership_suspend")).toHaveLength(0);
    expect(host.querySelector(".cloud-msg-error")?.textContent ?? "").toContain("必须填写原因");
    const noteInput = dialog.querySelector<HTMLInputElement>('input[aria-label="暂停/恢复原因"]')!;
    await type(noteInput, "风控核查");
    await clickIn(dialog, "确认暂停权益");
    expect(calls("admin_set_membership_suspend")).toHaveLength(1);
    expect(argsOf("admin_set_membership_suspend")).toMatchObject({ tenantId: 2, suspended: true, note: "风控核查" });
    expect(host.querySelector('dialog[open]')).toBeNull();
    expect(findRow().textContent).toContain("已暂停");
    expect(findRow().textContent).toContain("会员权益已暂停");
    expect(host.querySelector(".cloud-msg-success")?.textContent ?? "").toContain("已暂停 lin@example.com");

    // 恢复：二次确认后调用接口
    await clickIn(findRow(), "恢复权益");
    const dialog2 = host.querySelector('dialog[open]')!;
    expect(dialog2.textContent).toContain("恢复后");
    const note2 = dialog2.querySelector<HTMLInputElement>('input[aria-label="暂停/恢复原因"]')!;
    await type(note2, "复核无误");
    await clickIn(dialog2, "确认恢复权益");
    expect(calls("admin_set_membership_suspend")).toHaveLength(2);
    expect(argsOf("admin_set_membership_suspend", 1)).toMatchObject({ tenantId: 2, suspended: false, note: "复核无误" });
    expect(findRow().textContent).not.toContain("已暂停");
    expect(host.querySelector(".cloud-msg-success")?.textContent ?? "").toContain("已恢复 lin@example.com");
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

  it("申诉处理：通过退款申请调用退款接口，驳回必须填说明", async () => {
    backend.adminOrders = [];
    backend.adminUnmatched = [];
    backend.adminAppeals = [
      {
        id: 11, tenant_id: 2, email: "lin@example.com", kind: "refund_request", order_no: "TB000901",
        trade_no: "", paid_at: "", reason: "拍错了", eligible: true, status: "pending",
        admin_note: "", refund_no: "", created_at: 1_800_000_000, updated_at: 1_800_000_000, resolved_at: 0,
      },
      {
        id: 12, tenant_id: 2, email: "lin@example.com", kind: "not_credited", order_no: "",
        trade_no: "2026122022001456151613130888", paid_at: "2026-12-20 10:05", reason: "没到账", eligible: false,
        status: "pending", admin_note: "", refund_no: "", created_at: 1_800_000_100, updated_at: 1_800_000_100, resolved_at: 0,
      },
    ];
    await openAdmin();
    await section("订单与对账");
    const box = host.querySelector("#cloud-admin-orders")!;
    expect(box.textContent).toContain("申诉处理");
    expect(box.textContent).toContain("退款申请");
    expect(box.textContent).toContain("2026122022001456151613130888");
    // 不填说明 → 本地拦截
    await clickIn(host.querySelector(".membership-appeal-row")!, "驳回");
    expect(calls("admin_reject_billing_appeal")).toHaveLength(0);
    expect(host.textContent).toContain("驳回申诉必须填写说明");
    // 驳回 #12
    const row12 = [...host.querySelectorAll(".membership-appeal-row")].find((r) => r.textContent?.includes("2026122022001456151613130888"))!;
    const note12 = row12.querySelector<HTMLInputElement>('input[aria-label="申诉 12 处理说明"]')!;
    await type(note12, "流水查无此笔");
    await clickIn(row12, "驳回");
    expect(calls("admin_reject_billing_appeal")).toHaveLength(1);
    expect(argsOf("admin_reject_billing_appeal")).toMatchObject({ id: 12, note: "流水查无此笔" });
    // 通过 #11 并退款
    const row11 = [...host.querySelectorAll(".membership-appeal-row")].find((r) => r.textContent?.includes("TB000901"))!;
    const note11 = row11.querySelector<HTMLInputElement>('input[aria-label="申诉 11 处理说明"]')!;
    await type(note11, "核对未使用，全额退");
    await clickIn(row11, "通过并退款");
    expect(calls("admin_approve_billing_appeal")).toHaveLength(1);
    expect(argsOf("admin_approve_billing_appeal")).toMatchObject({ id: 11, note: "核对未使用，全额退" });
    expect(host.textContent).toContain("已通过并登记退款");
  });

  it("订单与对账：日终对账记录展示异常与各项计数", async () => {
    backend.adminOrders = [];
    backend.adminUnmatched = [];
    backend.adminAppeals = [];
    backend.adminDailyClose = [
      {
        day: "2026-12-19", checked_at: 1_800_000_000, fetched: 3, paid: 2, unmatched: 1,
        pending_orders: 1, unsettled_paid: 1, open_unmatched: 1, alipay_checked: false,
        alerts: "1 笔 2026-12-19 及以前的待认领流水尚未处理",
        created_at: 1_800_000_000,
      },
      {
        day: "2026-12-18", checked_at: 1_799_913_600, fetched: 2, paid: 2, unmatched: 0,
        pending_orders: 0, unsettled_paid: 0, open_unmatched: 0, alipay_checked: true,
        alerts: "", created_at: 1_799_913_600,
      },
    ];
    await openAdmin();
    await section("订单与对账");
    const box = host.querySelector("#cloud-admin-orders")!;
    expect(box.textContent).toContain("独立日终对账");
    const rows = [...box.querySelectorAll(".membership-daily-close")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("2026-12-19");
    expect(rows[0].textContent).toContain("有异常");
    expect(rows[0].textContent).toContain("查到流水 3 条");
    expect(rows[0].textContent).toContain("未关闭订单 1");
    expect(rows[0].textContent).toContain("已支付未结算 1");
    expect(rows[0].textContent).toContain("待认领未处理 1");
    expect(rows[0].textContent).toContain("未调用支付宝查账");
    expect(rows[0].querySelector(".membership-daily-close-alert")!.textContent).toContain("待认领流水尚未处理");
    expect(rows[1].textContent).toContain("正常");
    expect(rows[1].querySelector(".membership-daily-close-alert")).toBeNull();
    expect(rows[1].textContent).not.toContain("未调用支付宝查账");
  });

  it("待认领流水可补开已支付订单：必须填邮箱与原因，补开后流水关联", async () => {
    backend.adminOrders = [];
    backend.adminAppeals = [];
    backend.adminDailyClose = [];
    backend.adminUnmatched = [
      {
        id: 9, trade_no: "2026121922001456151613130999", amount_cents: 1997, trans_dt: "2026-12-19 21:48:12",
        other_account: "**辰", type_tag: "收入", reason: "金额不符", status: "pending",
        linked_order_no: null, note: "", created_at: 1_700_000_600,
      },
    ];
    await openAdmin();
    await section("订单与对账");
    const box = host.querySelector("#cloud-admin-orders")!;
    await clickIn(box, "补开已支付订单");
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.textContent).toContain("补开已支付订单");
    expect(dialog.textContent).toContain("¥19.97");
    // 什么都不填 → 本地拦截，不发请求
    await clickIn(dialog, "确认补开");
    expect(calls("admin_reopen_unmatched")).toHaveLength(0);
    expect(host.textContent).toContain("请填写要补开的用户邮箱");
    const email = dialog.querySelector<HTMLInputElement>('input[aria-label="补开订单用户邮箱"]')!;
    await type(email, "Lin@Example.com");
    // 不填原因 → 本地拦截
    await clickIn(dialog, "确认补开");
    expect(calls("admin_reopen_unmatched")).toHaveLength(0);
    expect(host.textContent).toContain("补开订单必须填写原因");
    const tier = dialog.querySelector<HTMLSelectElement>('select[aria-label="补开订单套餐"]')!;
    expect(tier.value).toBe("plus");
    const period = dialog.querySelector<HTMLSelectElement>('select[aria-label="补开订单周期"]')!;
    expect(period.value).toBe("1");
    const note = dialog.querySelector<HTMLInputElement>('input[aria-label="补开订单原因"]')!;
    await type(note, "用户付款时订单已过期，金额一致");
    await clickIn(dialog, "确认补开");
    expect(calls("admin_reopen_unmatched")).toHaveLength(1);
    expect(argsOf("admin_reopen_unmatched")).toMatchObject({
      id: 9, email: "lin@example.com", tier: "plus", months: 1, note: "用户付款时订单已过期，金额一致",
    });
    expect(host.querySelector('dialog[open]')).toBeNull();
    const msg = host.querySelector(".cloud-msg-success")?.textContent ?? "";
    expect(msg).toContain("已为 lin@example.com 补开已支付订单 TBREOPEN0001");
    expect(msg).toContain("流水分录已关联");
    const text = host.querySelector("#cloud-admin-orders")!.textContent ?? "";
    expect(text).toContain("已处理（linked → TBREOPEN0001）");
    expect(text).toContain("TBREOPEN0001");
    expect(backend.adminUnmatched[0].status).toBe("linked");
    expect(backend.adminOrders?.some((o) => o.order_no === "TBREOPEN0001" && o.status === "paid")).toBe(true);
  });

  it("订单与对账：运营任务、退款任务与支付指标可展示并完成处理", async () => {
    backend.adminOrders = [];
    backend.adminUnmatched = [];
    backend.adminAppeals = [];
    backend.adminDailyClose = [];
    backend.adminRefunds = [
      {
        refund_no: "RF0001", order_no: "TB000950", tenant_id: 2, amount_cents: 1000,
        channel_refund_no: "", status: "pending", note: "部分付款超时关闭", operator: "system:auto_partial",
        source: "partial_closed", trade_no: "TXN950", created_at: 1_800_000_000, resolved_at: null,
      },
    ];
    backend.adminOpsTasks = [
      {
        id: 7, kind: "refund", ref_no: "RF0001", priority: 1, status: "open",
        suggestion: "待打款退款 1000 分，请线下转账后标记完成", due_at: 1_800_086_400,
        created_at: 1_800_000_000, updated_at: 1_800_000_000, resolved_by: "", resolved_at: null,
      },
    ];
    backend.adminBillingMetrics = {
      unmatched_pending: 2, unmatched_pending_24h: 1, partial_open: 1, closed_refund_due: 1,
      refunds_pending: 1, refunds_pending_amount_cents: 1000, daily_close_failed: 0,
      tasks_open: 1, tasks_overdue: 0, paid_orders_24h: 3, unmatched_empty_payer_7d: 0,
    };
    await openAdmin();
    await section("订单与对账");
    const box = host.querySelector("#cloud-admin-orders")!;
    expect(box.textContent).toContain("支付健康指标");
    expect(box.textContent).toContain("待打款退款任务");
    expect(box.textContent).toContain("已关闭待退款单");
    expect(box.textContent).toContain("运营任务队列");
    expect(box.textContent).toContain("部分付款超时关闭");
    expect(box.textContent).toContain("线下打款与退款记录");
    const refundRow = [...box.querySelectorAll(".cloud-list-row")].find((r) =>
      r.textContent?.includes("RF0001 · 订单 TB000950"),
    )!;
    expect(refundRow).toBeDefined();
    expect(refundRow.textContent).toContain("待打款");
    // 待打款任务：不填说明被本地拦截
    const refundBtn = [...refundRow.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("标记已打款"),
    )!;
    await press(refundBtn, "标记已打款");
    expect(calls("admin_complete_refund")).toHaveLength(0);
    expect(host.textContent).toContain("完成退款任务必须填写打款说明或流水号");
    const refundInputs = [...refundRow.querySelectorAll<HTMLInputElement>("input")];
    await type(refundInputs[0], "ALI-REFUND-001");
    await type(refundInputs[1], "支付宝线下转账");
    await press(refundBtn, "标记已打款");
    expect(calls("admin_complete_refund")).toHaveLength(1);
    expect(argsOf("admin_complete_refund")).toMatchObject({
      refundNo: "RF0001", channelRefundNo: "ALI-REFUND-001", note: "支付宝线下转账",
    });
    // 运营任务：填说明后标记已处理
    const taskRow = [...box.querySelectorAll(".cloud-list-row")].find((r) =>
      r.textContent?.includes("#7") && r.textContent?.includes("待打款退款"),
    )!;
    expect(taskRow).toBeDefined();
    const noteInput = taskRow.querySelector<HTMLInputElement>('input[aria-label="任务 7 处理说明"]')!;
    await type(noteInput, "已在支付宝打款");
    const doneBtn = [...taskRow.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("标记已处理"),
    )!;
    await press(doneBtn, "标记已处理");
    expect(calls("admin_done_billing_task")).toHaveLength(1);
    expect(argsOf("admin_done_billing_task")).toMatchObject({ id: 7, note: "已在支付宝打款" });
  });

  it("兑换码分区：生成后只展示一次原码，并列出历史兑换码与批次可停用", async () => {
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
    // 数量字段 + 批次限制字段
    const countField = fields.find((f) => f.type === "number" && f.getAttribute("max") === "500")!;
    await type(countField, "3");
    const limitField = fields.find((f) => f.type === "number" && f.getAttribute("max") === "50")!;
    await type(limitField, "1");
    const capField = fields.find((f) => f.type === "number" && f.getAttribute("max") === "365")!;
    await type(capField, "60");
    const allowedField = fields.find((f) => f.placeholder === "仅该用户可兑换")!;
    await type(allowedField, "lin@example.com");
    await clickIn(form, "生成");
    expect(calls("admin_create_code_batch")).toHaveLength(1);
    expect(argsOf("admin_create_code_batch")).toMatchObject({
      count: 3,
      tier: "plus",
      allowedEmail: "lin@example.com",
      perUserLimit: 1,
      userDaysCap: 60,
    });
    text = host.querySelector("#cloud-admin-codes")!.textContent ?? "";
    expect(text).toContain("刚生成的兑换码（只显示这一次）");
    expect(text).toContain("BATCH00001");
    expect(text).toContain("下载原码 CSV");
    // 批次面板：列出刚生成的批次，查看详情并停用
    expect(text).toContain("兑换码批次");
    expect(text).toContain("CB000001");
    expect(text).toContain("仅 lin@example.com");
    await clickIn(host.querySelector("#cloud-admin-codes")!, "查看名单");
    expect(calls("admin_code_batch_detail")).toHaveLength(1);
    expect(host.querySelector('[aria-label="批次详情"]')!.textContent).toContain("该批次还没有兑换记录");
    await clickIn(host.querySelector("#cloud-admin-codes")!, "停用批次");
    const dialog = host.querySelector('dialog[open]')!;
    expect(dialog.textContent).toContain("未兑换的 3 个码将立即失效");
    await clickIn(dialog, "确认停用");
    expect(calls("admin_disable_code_batch")).toHaveLength(1);
    expect(argsOf("admin_disable_code_batch")).toMatchObject({ id: 1, note: "" });
    expect(host.querySelector(".cloud-msg-success")?.textContent ?? "").toContain("已停用");
    // 单码停用仍可用
    await clickIn(host.querySelector("#cloud-admin-codes")!, "停用");
    expect(calls("admin_disable_membership_code")).toHaveLength(1);
    expect(argsOf("admin_disable_membership_code").id).toBe("abcd1234efgh");
  });
});

/**
 * 顶栏的会员等级徽章（设计稿 design-prototype/cloud-badge）。
 *
 * 徽章是「云端」按钮右边独立的 `.cloud-tier-entry` 按钮（.cloud-tier 胶囊在它里面）：
 * 点「云端」进云端中心并定位会员卡，点徽章直开会员中心概览；
 * 未读红点仍留在「云端」入口上，徽章与它的结构顺序保持不变。
 *
 * 断言里的短名、档位名、title 文案全部逐字写死，不从被测的 TIER_ART 表读取。
 */
describe("云端入口会员等级徽章", () => {
  const future = () => Math.floor(Date.now() / 1000) + 20 * 86_400;

  function paidStatus(tier: "starter" | "plus" | "pro" | "max", extra: Partial<MembershipStatus> = {}) {
    const meta = {
      starter: { name: "Starter", subtitle: "轻享版" },
      plus: { name: "Plus", subtitle: "个人版" },
      pro: { name: "Pro", subtitle: "畅享版" },
      max: { name: "Max", subtitle: "专业版" },
    }[tier];
    return status({
      tier,
      ...meta,
      current_period_end: future(),
      subscription_tier: tier,
      subscription_source: "purchase",
      ...extra,
    });
  }

  async function entryBadge() {
    loggedIn({ membership: paidStatus("plus") });
    backend.membershipPlans = plans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    return host.querySelector<HTMLButtonElement>(".cloud-tier-entry")!;
  }

  it("Plus 会员：顶栏徽章显示 Plus 胶囊与皇冠图标，title / aria-label 写全", async () => {
    const entry = await entryBadge();
    const pill = entry.querySelector<HTMLElement>(".cloud-tier")!;
    expect(pill).not.toBeNull();
    expect(pill.dataset.tier).toBe("plus");
    expect(pill.textContent).toBe("Plus");
    // 图标是真实挂上的（lucide 渲染成 svg），不只是文字
    expect(pill.querySelector("svg")).not.toBeNull();
    expect(entry.title).toContain("会员方案：Plus（个人版），有效期至");
    expect(entry.getAttribute("aria-label")).toBe(`会员中心：${entry.title}`);
  });

  it.each([
    ["pro", "Pro", true],
    ["max", "Max", true],
    ["starter", "Starter", false],
  ] as const)(
    "%s 会员：顶栏胶囊短名与图标按档位区分",
    async (tier, label, hasIcon) => {
      loggedIn({ membership: paidStatus(tier) });
      backend.membershipPlans = plans();
      backend.membershipStatus = paidStatus(tier);
      backend.membershipOrders = [];
      backend.membershipNotices = { notices: [], unread: 0 };
      await mount();
      const pill = host.querySelector<HTMLElement>(".cloud-tier-entry .cloud-tier")!;
      expect(pill.dataset.tier).toBe(tier);
      expect(pill.textContent).toBe(label);
      expect(pill.querySelector("svg") !== null).toBe(hasIcon);
    },
  );

  it.each([
    ["legacy_pro", "Pro"],
    ["legacy_invite", "邀请版"],
  ] as const)(
    "历史档 %s：统一置灰、不带图标，短名去掉 Legacy 前缀显示 %s",
    async (tier, label) => {
      const legacy = status({
        tier,
        name: tier === "legacy_pro" ? "Legacy Pro" : "Legacy Invite",
        subtitle: tier === "legacy_pro" ? "历史 Pro" : "历史邀请档",
        // 历史档来自 tenants.plan，没有订阅到期时间
        current_period_end: null,
        subscription_tier: null,
        subscription_source: "legacy",
      });
      loggedIn({ membership: legacy });
      backend.membershipPlans = plans();
      backend.membershipStatus = legacy;
      backend.membershipOrders = [];
      backend.membershipNotices = { notices: [], unread: 0 };
      await mount();
      const pill = host.querySelector<HTMLElement>(".cloud-tier-entry .cloud-tier")!;
      expect(pill.dataset.tier).toBe(tier);
      expect(pill.textContent).toBe(label);
      expect(pill.querySelector("svg")).toBeNull();
      expect(host.querySelector<HTMLButtonElement>(".cloud-tier-entry")!.title).toContain("历史权益长期有效");
    },
  );

  it("已暂停优先于档位：顶栏显示警示色「已暂停」，title 带原档位与保留有效期", async () => {
    const until = future();
    loggedIn({
      membership: status({
        tier: "free",
        suspended: true,
        suspended_tier: "plus",
        suspended_until: until,
        suspended_note: "风控核查",
      }),
    });
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    const pill = host.querySelector<HTMLElement>(".cloud-tier-entry .cloud-tier")!;
    expect(pill.dataset.tier).toBe("suspended");
    expect(pill.textContent).toBe("已暂停");
    expect(pill.querySelector("svg")).toBeNull();
    expect(host.querySelector<HTMLButtonElement>(".cloud-tier-entry")!.title).toContain("会员已暂停：Plus（个人版）");
    expect(host.querySelector<HTMLButtonElement>(".cloud-tier-entry")!.title).toContain("恢复后继续生效");
  });

  it("Free 不显示徽标：按钮保持原样（无胶囊、无徽章按钮、无 aria-label）", async () => {
    loggedIn({ membership: status() });
    await mount();
    expect(host.querySelector(".cloud-tier-entry")).toBeNull();
    expect(host.querySelector(".cloud-tier")).toBeNull();
    expect(host.querySelector<HTMLButtonElement>(".cloud-entry")!.getAttribute("aria-label")).toBeNull();
    expect(host.querySelector<HTMLButtonElement>(".cloud-entry")!.title).toBe("云端");
  });

  it("已到期回落不显示徽标", async () => {
    const expired = status({
      tier: "plus",
      name: "Plus",
      subtitle: "个人版",
      current_period_end: Math.floor(Date.now() / 1000) - 60,
      subscription_tier: "plus",
    });
    loggedIn({ membership: expired });
    await mount();
    expect(host.querySelector(".cloud-tier-entry")).toBeNull();
    expect(host.querySelector(".cloud-tier")).toBeNull();
  });

  it("旧服务端（dashboard 没有 membership 字段）不显示徽标", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "lin@example.com", device_id: 1 });
    backend.cloudDashboard = {
      email: "lin@example.com",
      is_admin: false,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    await mount();
    expect(host.querySelector(".cloud-tier-entry")).toBeNull();
    expect(host.querySelector(".cloud-tier")).toBeNull();
    expect(host.querySelector<HTMLButtonElement>(".cloud-entry")!.title).toBe("云端");
  });

  it("未读红点仍在「云端」入口上、位于徽章按钮之前，且自身 aria-label 不受影响", async () => {
    loggedIn({ membership: paidStatus("plus"), unread: 2 });
    backend.membershipPlans = plans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 2 };
    await mount();
    const entry = host.querySelector<HTMLButtonElement>(".cloud-entry")!;
    expect(entry.querySelector(".cloud-tier")).toBeNull();
    expect(entry.querySelector(".membership-unread")!.textContent).toBe("2");
    expect(entry.querySelector(".membership-unread")!.getAttribute("aria-label")).toBe("2 条未读通知");
    // 结构顺序：云端入口（含红点）在前、徽章按钮在后，红点是云端入口的最后一个子节点
    const nodes = [...entry.children].map((e) => e.className);
    expect(nodes[nodes.length - 1]).toBe("membership-unread");
    const right = host.querySelector(".app-sidebar .sidebar-nav")!;
    const order = [...right.children].findIndex((e) => e.classList.contains("cloud-tier-entry"));
    const cloudIndex = [...right.children].findIndex((e) => e.classList.contains("cloud-entry"));
    expect(cloudIndex).toBeGreaterThanOrEqual(0);
    expect(order).toBeGreaterThan(cloudIndex);
    expect(host.querySelector(".cloud-tier-entry .cloud-tier")!.textContent).toBe("Plus");
  });

  it("工作区和会员入口在侧栏，折叠按钮与窗口控件留在主栏", async () => {
    await mount();
    expect(host.querySelector(".app-sidebar .sidebar-nav .cloud-entry")).not.toBeNull();
    expect(host.querySelectorAll(".sidebar-collapse")).toHaveLength(1);
    expect(host.querySelector(".shell-topbar .sidebar-collapse")).not.toBeNull();
    expect(host.querySelector(".shell-topbar .window-controls")).not.toBeNull();
  });

  it("会员概览展示 Pro 徽章，套餐卡只显示一次档位名称", async () => {
    loggedIn({ membership: paidStatus("pro") });
    backend.membershipPlans = plans();
    backend.membershipStatus = paidStatus("pro");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    expect(summaryCard().querySelector(".tier-emblem")!.getAttribute("data-tier")).toBe("pro");
    const member = await openPlans();
    const plansEl = member.querySelector('[aria-label="套餐比较"]')!;
    expect(plansEl.querySelector('.ma-levels [data-tier="starter"]')!.textContent?.match(/Starter/g)).toHaveLength(1);
    await clickIn(member, "会员概览");
    const card = member.querySelector('[aria-label="当前会员"]')!;
    expect(card.querySelector(".ma-seal")!.getAttribute("data-tier")).toBe("pro");
    // 会员卡里仍保留生效中与档位全称
    expect(card.textContent).toContain("Pro");
    expect(card.textContent).toContain("生效中");
  });
});


/**
 * 会员体验优化（P0–P2）。
 *
 * 守卫变红证明（按 guard-test-must-go-red 三步验收过）：
 * - P0-1 当前档续费：把 PlanCompare 的 `tierRank(plan.tier) < tierRank(currentTier)` 改回 `<=`，
 *   「Max 会员当前档可续费」「Plus 会员当前档可续费」两条精确变红，按钮文案退回「当前档位更高」；
 * - P0-2 点「云端」回概览定位会员卡：把 CloudCenterView 的 focusSignal effect 删掉，
 *   「切换分区后点云端回概览并聚焦会员卡」变红；
 * - P2-8 点档位徽章直开会员中心：把 App.tsx 的 `cloud-tier-entry` 按钮 onClick 改回 `navigate("cloud")`，
 *   「点顶栏档位徽章直开会员中心概览」变红；
 * - P1-3 一键续费 / P1-4 套餐差异与省多少 / P1-5 入口滚动聚焦 / P1-6 窄窗短名 / P1-7 权益详情折叠 /
 *   P2-9 收款码放大 / P2-10 到期系统通知：各自只对应一处实现，改回旧写法即精确变红。
 */
describe("会员体验优化", () => {
  function paidStatus(tier: "starter" | "plus" | "pro" | "max", extra: Partial<MembershipStatus> = {}) {
    const meta = {
      starter: { name: "Starter", subtitle: "轻享版" },
      plus: { name: "Plus", subtitle: "个人版" },
      pro: { name: "Pro", subtitle: "畅享版" },
      max: { name: "Max", subtitle: "专业版" },
    }[tier];
    return status({
      tier,
      ...meta,
      current_period_end: Math.floor(Date.now() / 1000) + 20 * 86_400,
      subscription_tier: tier,
      subscription_source: "purchase",
      first_purchase_used: true,
      ...extra,
    });
  }

  function maxPlans(): MembershipPlan[] {
    const base = plans();
    return [
      ...base,
      {
        tier: "pro", name: "Pro", subtitle: "畅享版", monthly_price_cents: 1290,
        max_tasks: 40, max_accounts: 50, max_devices: 5, daily_runs: 400, log_retention_days: 60,
        webhook: true, batch_create: true, ai_daily_limit: 400, sort_order: 3, periods: [{ months: 1, price_cents: 1290, first_price_cents: 390 }],
      },
      {
        tier: "max", name: "Max", subtitle: "专业版", monthly_price_cents: 2490,
        max_tasks: 100, max_accounts: 100, max_devices: 10, daily_runs: 800, log_retention_days: 90,
        webhook: true, batch_create: true, ai_daily_limit: 800, sort_order: 4,
        periods: [{ months: 1, price_cents: 2490, first_price_cents: null }],
      },
    ];
  }

  it("P0-1 Plus 会员：当前档显示「续费此档」且可点，低档禁用「当前档位更高」，高档可订阅", async () => {
    loggedIn({ membership: paidStatus("plus") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    const plansEl = member.querySelector('[aria-label="套餐比较"]')!;
    expect([...plansEl.querySelectorAll<HTMLElement>(".ma-levels button")].map(card => card.dataset.tier))
      .toEqual(["free", "starter", "plus", "pro", "max"]);
    // 首购资格已用：不显示划线原价
    expect(plansEl.querySelector(".ma-levels del")).toBeNull();
    expect(plansEl.querySelector(".ma-summary del")).toBeNull();
    expect((await selectPlan(plansEl, "max")).textContent).toBe("订阅 Max");
    const plusBtn = await selectPlan(plansEl, "plus");
    expect(plusBtn.textContent).toBe("续费此档");
    expect(plusBtn.disabled).toBe(false);
    const starterBtn = await selectPlan(plansEl, "starter");
    expect(starterBtn.textContent).toBe("当前档位更高");
    expect(starterBtn.disabled).toBe(true);
    const proBtn = await selectPlan(plansEl, "pro");
    expect(proBtn.textContent).toBe("订阅 Pro");
    expect(proBtn.disabled).toBe(false);
    // 点当前档按钮真的能下单（首购已用 → 牌价 1990，含识别尾差 7 分）
    expect(calls("create_membership_order")).toHaveLength(0);
    await press(await selectPlan(plansEl, "plus"), "续费此档");
    expect(calls("create_membership_order")).toHaveLength(1);
    expect(argsOf("create_membership_order")).toMatchObject({ tier: "plus", months: 1 });
  });

  it("无季付报价时不能提交订单，切回月付恢复可用", async () => {
    loggedIn({ membership: paidStatus("plus") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    await selectPlan(member, "max");
    await clickIn(member, "季付 · 9.5 折");
    const buy = member.querySelector<HTMLButtonElement>(".ma-summary .ma-main")!;
    expect(buy.disabled).toBe(true);
    expect(buy.textContent).toBe("暂不支持该周期");
    expect(calls("create_membership_order")).toHaveLength(0);
    await clickIn(member, "月付");
    expect(buy.disabled).toBe(false);
    expect(buy.textContent).toBe("订阅 Max");
  });

  it("订单按付款状态筛选，区分到账金额与应付金额", async () => {
    loggedIn();
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = status();
    backend.membershipOrders = [order(), order({ order_no: "TB000002", status: "paid", paid_cents: 1995 })];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("订单记录");
    const list = member.querySelector(".ma-list")!;
    await clickIn(member, "已支付");
    expect(list.querySelectorAll("summary")).toHaveLength(1);
    expect(list.querySelector("summary")?.textContent).toContain("¥19.95");
    await clickIn(member, "待支付");
    expect(list.querySelectorAll("summary")).toHaveLength(1);
    expect(list.querySelector("summary")?.textContent).toContain("¥19.97");
    expect(list.textContent).toContain("继续支付");
    await clickIn(member, "全部");
    expect(list.querySelectorAll("summary")).toHaveLength(2);
  });

  it("P0-1 Max 会员：最高档仍能续费（之前所有档位都被禁用）", async () => {
    loggedIn({ membership: paidStatus("max") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("max");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    const plansEl = member.querySelector('[aria-label="套餐比较"]')!;
    expect((await selectPlan(plansEl, "pro")).textContent).toBe("当前档位更高");
    const maxBtn = await selectPlan(plansEl, "max");
    expect(maxBtn.textContent).toBe("续费此档");
    expect(maxBtn.disabled).toBe(false);
    await press(maxBtn, "续费此档");
    expect(calls("create_membership_order")).toHaveLength(1);
    expect(argsOf("create_membership_order")).toMatchObject({ tier: "max", months: 1 });
  });

  it("P0-1 历史档不可购买：套餐卡按钮禁用并提示「历史权益无需购买」", async () => {
    const legacy = status({
      tier: "legacy_pro", name: "Legacy Pro", subtitle: "历史 Pro",
      current_period_end: null, subscription_tier: null, subscription_source: "legacy",
    });
    loggedIn({ membership: legacy });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = legacy;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    // 历史档没有「续费 / 升级」可做：摘要卡主按钮改为次级样式的「查看套餐对比」，并说明长期有效
    const summary = summaryCard();
    const main = [...summary.querySelectorAll<HTMLButtonElement>(".membership-card-actions button")][0];
    expect(main.textContent).toBe("查看套餐对比");
    expect(main.className).not.toContain("btn-primary");
    expect(summary.textContent).toContain("历史权益长期有效");
    expect(summary.textContent).toContain("无需续费");
    await press(main, "查看套餐对比");
    const member = memberPage();
    const plansEl = member.querySelector('[aria-label="套餐比较"]')!;
    // 套餐比较顶部有只读说明；所有付费档禁用并提示「历史权益无需购买」
    expect(member.querySelector(".membership-legacy-note")!.textContent).toContain("无需续费也不能回退");
    for (const tier of ["starter", "plus", "pro", "max"]) {
      const btn = await selectPlan(plansEl, tier);
      expect(btn.textContent).toBe("历史权益无需购买");
      expect(btn.disabled).toBe(true);
    }
  });

  it("P0-2 切换分区后点顶栏「云端」回到概览并聚焦会员卡", async () => {
    loggedIn({ membership: paidStatus("plus") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    await press(host.querySelector<HTMLButtonElement>("#cloud-tab-runs"), "执行记录");
    expect(host.querySelector("#cloud-tab-runs")!.getAttribute("aria-selected")).toBe("true");
    expect(host.querySelector('[aria-label="会员摘要"]')).toBeNull();
    // 顶栏「云端」入口：回概览并聚焦会员摘要卡
    await press(host.querySelector<HTMLButtonElement>(".cloud-entry"), "云端");
    expect(host.querySelector("#cloud-tab-overview")!.getAttribute("aria-selected")).toBe("true");
    const card = host.querySelector<HTMLElement>('[aria-label="会员摘要"]')!;
    expect(card).not.toBeNull();
    expect(document.activeElement).toBe(card);
  });

  it("P2-8 点顶栏档位徽章直开会员中心概览，不切到云端中心", async () => {
    loggedIn({ membership: paidStatus("plus") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    expect(host.querySelector("#view-plan")!.hasAttribute("hidden")).toBe(false);
    await press(host.querySelector<HTMLButtonElement>(".cloud-tier-entry"), "Plus 徽章");
    expect(host.querySelector("#view-plan")!.hasAttribute("hidden")).toBe(true);
    expect(host.querySelector("#view-cloud")!.hasAttribute("hidden")).toBe(true);
    expect(host.querySelector(".cloud-tier-entry")?.getAttribute("aria-current")).toBe("page");
    const dialog = memberPage();
    // 落在会员卡概览，而不是套餐比较
    const card = dialog.querySelector('[aria-label="当前会员"]')!;
    expect(card).not.toBeNull();
    expect(card.textContent).toContain("Plus");
    expect(dialog.querySelector('[aria-label="套餐比较"]')).toBeNull();
    await clickIn(card, "续费会员");
    expect(dialog.querySelector('[aria-label="套餐比较"]')).not.toBeNull();
  });

  it("P1-3 到期提醒条给出一键续费：按当前档月付价直接下单", async () => {
    const soon = Math.floor(Date.now() / 1000) + 2 * 86_400;
    const expiring = paidStatus("plus", { current_period_end: soon });
    loggedIn({ membership: expiring });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = expiring;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const summary = summaryCard();
    const warn = summary.querySelector(".membership-expiring")!;
    expect(warn.textContent).toContain("天后到期");
    // 旁边仍保留「比较其他套餐」入口
    expect([...warn.querySelectorAll("button")].some((b) => b.textContent?.trim() === "比较其他套餐")).toBe(true);
    // 首购已用 → 牌价 ¥19.9；点摘要卡的一键续费：打开会员中心并自动按当前档月付价下单
    await clickIn(warn, "续费 1 个月 ¥19.9");
    expect(calls("create_membership_order")).toHaveLength(1);
    expect(argsOf("create_membership_order")).toMatchObject({ tier: "plus", months: 1 });
    expect(memberPage()).not.toBeNull();
    const pay = topDialog();
    expect(pay.getAttribute("aria-label")).toBe("订单支付");
    expect(pay.textContent).toContain("扫码支付");
  });

  it.each(["档位", "价格", "有效期", "月付下架"])("一键续费时%s已变动：返回套餐比较，不按新条件自动下单", async change => {
    const end = Math.floor(Date.now() / 1000) + 2 * 86_400;
    const expiring = paidStatus("plus", { current_period_end: end });
    loggedIn({ membership: expiring });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = expiring;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const warn = summaryCard().querySelector(".membership-expiring")!;
    if (change === "档位") backend.membershipStatus = paidStatus("max", { current_period_end: end });
    if (change === "有效期") backend.membershipStatus = paidStatus("plus", { current_period_end: end + 30 * 86_400 });
    if (change === "价格" || change === "月付下架") {
      backend.membershipPlans = maxPlans().map(plan => plan.tier !== "plus" ? plan : {
        ...plan, periods: change === "价格" ? [{ months: 1, price_cents: 2490, first_price_cents: null }] : [],
      });
    }
    await clickIn(warn, "续费 1 个月 ¥19.9");
    expect(calls("create_membership_order")).toHaveLength(0);
    expect(memberPage().querySelector('[aria-label="套餐比较"]')).not.toBeNull();
    expect(memberPage().textContent).toContain("请重新确认续费方案");
  });

  it("P1-4 套餐卡展示比当前多哪些与多周期省多少", async () => {
    loggedIn({ membership: paidStatus("starter") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("starter");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    const plansEl = member.querySelector('[aria-label="套餐比较"]')!;
    // Starter 当前 5 任务 / 10 账号 / 100 次/日 / AI 80；Plus 15 / 30 / 300 / AI 200
    const summary = plansEl.querySelector(".ma-summary")!;
    await selectPlan(plansEl, "plus");
    expect(summary.textContent).toContain("比当前多 10 个任务、20 个账号、每日 200 次、AI 120 次/日");
    await selectPlan(plansEl, "starter");
    expect(summary.textContent).not.toContain("比当前");
    await selectPlan(plansEl, "free");
    expect(summary.textContent).toContain("比当前少 4 个任务、7 个账号、每日 70 次、AI 50 次/日");
    await selectPlan(plansEl, "plus");
    await clickIn(plansEl, "季付 · 9.5 折");
    expect(summary.textContent).toContain("约 ¥18.9 / 月");
    expect(summary.textContent).toContain("比月付省 ¥3");
  });

  it("P1-5 在右侧切换订单记录和推荐有礼时只显示所选分区", async () => {
    loggedIn({ membership: paidStatus("plus") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openMembership("会员详情");
    await clickIn(member, "订单与记录");
    expect(member.querySelector(".membership-orders")).not.toBeNull();
    expect(member.querySelector('[aria-label="当前会员"]')).toBeNull();
    await clickIn(member, "邀请有礼");
    expect(member.querySelector('[aria-label="推荐有礼"]')).not.toBeNull();
    expect(member.querySelector(".membership-orders")).toBeNull();
  });

  it("P1-6 窄窗：独立徽章按钮收起，云端按钮内用档位短名替换「云端」", async () => {
    loggedIn({ membership: paidStatus("plus"), unread: 1 });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("plus");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    const entry = host.querySelector<HTMLButtonElement>(".cloud-entry")!;
    expect(entry.querySelector(".cloud-entry-label")!.textContent).toBe("云端");
    expect(entry.querySelector(".cloud-entry-short")!.textContent).toBe("Plus");
    // 徽章按钮在窄窗收起、短名在云端按钮里的真实样式规则由 scripts/membership-badge-css.test.mjs 守卫
    expect(host.querySelector(".cloud-tier-entry")).not.toBeNull();
    expect(entry.querySelector(".cloud-entry-short")).not.toBeNull();
  });

  it("P1-7 会员首屏展示累计成果，来源、赠送和支持说明收进权益详情", async () => {
    const giftEnd = Math.floor(Date.now() / 1000) + 10 * 86_400;
    const withExtras = status({
      tier: "starter", name: "Starter", subtitle: "轻享版",
      current_period_end: giftEnd, subscription_tier: "starter",
      subscription_source: "grant", subscription_source_ref: "register_gift_2026:2",
      entitlements: {
        cloud_tasks: 5, cloud_accounts: 10, devices: 2, daily_cloud_runs: 100,
        log_retention_days: 15, webhook: false, batch_create: false, ai_daily_limit: 80,
      },
      achievements: { today_done: 3, total_success: 128, hosted_tasks: 2, streak_days: 9, timezone: "Asia/Shanghai" },
      register_gift: { granted: true, tier: "starter", tier_name: "Starter", tier_subtitle: "轻享版", months: 1, end_at: giftEnd, active: true },
    });
    loggedIn({ membership: withExtras });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = withExtras;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    // 摘要卡不铺开这些细节
    expect(summaryCard().textContent).not.toContain("来源：新用户注册赠送");
    const member = await openMembership("会员详情");
    const card = member.querySelector('[aria-label="当前会员"]')!;
    // 首屏：档位、到期、占用指标
    expect(card.querySelector(".ma-name")!.textContent).toContain("Starter");
    expect(card.querySelector('[aria-label="额度用量"]')!.textContent).toContain("云端任务");
    // 细节都在折叠里，默认不展开
    const details = card.querySelector<HTMLDetailsElement>("details.membership-details")!;
    expect(details).not.toBeNull();
    expect(details.open).toBe(false);
    expect(details.querySelector("summary")!.textContent).toContain("权益详情");
    // 折叠内仍保留全部信息（文本查询不受 details 展开状态影响）
    expect(details.textContent).toContain("来源：新用户注册赠送");
    expect(details.textContent).toContain("注册赠送：已赠送 1 个月 Starter 会员");
    expect(card.querySelector(':scope > [aria-label="累计成果"]')!.textContent).toContain("累计成功");
    expect(details.textContent).toContain("云端 AI：每日 80 次请求");
    expect(details.textContent).not.toContain("人工支持");
    expect(details.textContent).toContain("本地功能始终免费，不受会员影响");
    // 首屏的会员卡直接子节点里不再出现这些细节（防止改回平铺）
    expect(card.querySelector(":scope > p.membership-source")).toBeNull();
    expect(details.querySelector('[aria-label="累计成果"]')).toBeNull();
  });

  it("P2-9 支付弹窗：收款码可点击放大，提供关闭大图；「我已完成付款」降为次级按钮", async () => {
    loggedIn({ membership: paidStatus("starter") });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = paidStatus("starter");
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await openCloud();
    const member = await openPlans();
    await selectPlan(member, "plus");
    await clickIn(member, "订阅 Plus");
    const dialog = topDialog();
    expect(dialog.getAttribute("aria-label")).toBe("订单支付");
    // 自动到账提示前置到状态行
    expect(dialog.textContent).toContain("窗口保持打开即可");
    const checkBtn = [...dialog.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "我已完成付款")!;
    expect(checkBtn).not.toBeNull();
    expect(checkBtn.className).not.toContain("btn-primary");
    // 收款码放大
    const zoomBtn = dialog.querySelector<HTMLButtonElement>('button[aria-label="放大收款码"]')!;
    expect(zoomBtn).not.toBeNull();
    await press(zoomBtn, "放大收款码");
    const big = dialog.querySelector('[aria-label="收款码大图"]')!;
    expect(big).not.toBeNull();
    expect(big.querySelector('img[alt="支付宝收款码大图"]')).not.toBeNull();
    await clickIn(big, "关闭大图");
    expect(dialog.querySelector('[aria-label="收款码大图"]')).toBeNull();
  });

  it("P2-10 会员到期前 3 天发一次系统通知，去重后重复刷新不再打扰；4 天外不发", async () => {
    const soon = Math.floor(Date.now() / 1000) + 2 * 86_400;
    const expiring = paidStatus("plus", { current_period_end: soon });
    loggedIn({ membership: expiring });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = expiring;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    const notifications = () => calls("plugin:notification|notify").map((c) => c[1] as { options: { title: string; body: string } });
    expect(notifications()).toHaveLength(1);
    const opts = notifications()[0].options;
    expect(opts.title).toContain("Plus 会员还剩 2 天到期");
    expect(opts.body).toContain("Plus（个人版）会员还剩 2 天到期");
    expect(opts.body).toContain("到期后按 Free 执行，不自动扣款");
  });

  it("P2-10 同一账号同一到期日已提醒过（本地记录）就不再发", async () => {
    const soon = Math.floor(Date.now() / 1000) + 2 * 86_400;
    const expiring = paidStatus("plus", { current_period_end: soon });
    // 预置上次启动留下的提醒记录（stamp 与 expiryReminder 同口径：tier|current_period_end）
    localStorage.setItem("timerbox.expiryNotice.lin@example.com", `plus|${soon}`);
    loggedIn({ membership: expiring });
    backend.membershipPlans = maxPlans();
    backend.membershipStatus = expiring;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    expect(calls("plugin:notification|notify")).toHaveLength(0);
  });

  it("P2-10 距到期超过 3 天与历史档不发到期系统通知", async () => {
    const later = Math.floor(Date.now() / 1000) + 10 * 86_400;
    loggedIn({ membership: paidStatus("plus", { current_period_end: later }) });
    await mount();
    expect(calls("plugin:notification|notify")).toHaveLength(0);
  });
});

/**
 * 会员操作统一进弹框（方案 A）：云端中心概览只留只读会员摘要卡，
 * 所有会员操作入口（套餐、订单、推荐、通知、兑换、续费、保留项）都从摘要卡进会员中心页面。
 *
 * 守卫变红证明：
 * - 把 CloudCenterView 的概览改回直接渲染 MembershipPart（两套会员页面并存），
 *   「云端中心概览只留只读摘要卡」在「不应出现套餐比较 / 订单记录」处变红；
 * - 把摘要卡历史档按钮改回「续费 / 升级」或去掉次级样式，历史档用例变红；
 * - 把 MembershipPart 的 goTab 改回直接 setTab（同分区再点不滚动），
 *   「同一入口再点一次仍回到区块」变红；
 * - 去掉 MembershipUpgradeDialog 的 initialDialog 透传，「概览入口直达对应弹窗」变红。
 */
describe("会员操作统一进弹框", () => {
  function paid(tier: "starter" | "plus" | "pro" | "max", extra: Partial<MembershipStatus> = {}) {
    const meta = {
      starter: { name: "Starter", subtitle: "轻享版" },
      plus: { name: "Plus", subtitle: "个人版" },
      pro: { name: "Pro", subtitle: "畅享版" },
      max: { name: "Max", subtitle: "专业版" },
    }[tier];
    return status({
      tier,
      ...meta,
      current_period_end: Math.floor(Date.now() / 1000) + 20 * 86_400,
      subscription_tier: tier,
      subscription_source: "purchase",
      first_purchase_used: true,
      ...extra,
    });
  }

  function mockAll(over: { membership?: MembershipStatus; unread?: number } = {}) {
    const m = over.membership ?? status();
    loggedIn({ membership: m, unread: over.unread ?? 0 });
    backend.membershipPlans = plans();
    backend.membershipStatus = m;
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: over.unread ?? 0 };
  }

  it("云端中心概览只留只读摘要卡：不再内嵌套餐比较、订单、推荐与额度详情", async () => {
    mockAll({ membership: paid("plus") });
    await openCloud();
    const page = host.querySelector("#view-cloud")!;
    const summary = summaryCard();
    // 摘要卡只有档位、到期、占用指标与入口链接
    expect(summary.textContent).toContain("Plus");
    expect(summary.textContent).toContain("续费 / 升级");
    expect(summary.querySelector(".membership-metrics")).not.toBeNull();
    // 会员操作区块全部不在页面里
    expect(page.querySelector('[aria-label="套餐比较"]')).toBeNull();
    expect(page.querySelector('[aria-label="订单记录"]')).toBeNull();
    expect(page.querySelector('[aria-label="推荐有礼"]')).toBeNull();
    expect(page.querySelector('[aria-label="额度用量"]')).toBeNull();
    expect(page.querySelector('[aria-label="当前会员"]')).toBeNull();
    // 同一时刻只有一个会员组件实例：摘要卡在页面里，会员中心数据只在打开弹框后才拉
    expect(calls("get_membership_status")).toHaveLength(0);
    expect(calls("get_membership_plans")).toHaveLength(0);
  });

  it("历史档主按钮改为「查看套餐对比」：不加主色、不写续费，并说明长期有效", async () => {
    const legacy = status({
      tier: "legacy_invite",
      name: "Legacy Invite",
      subtitle: "历史邀请档",
      current_period_end: null,
      subscription_tier: null,
      subscription_source: "legacy",
    });
    mockAll({ membership: legacy });
    await openCloud();
    const summary = summaryCard();
    const main = [...summary.querySelectorAll<HTMLButtonElement>(".membership-card-actions button")][0];
    expect(main.textContent).toBe("查看套餐对比");
    expect(main.className).not.toContain("btn-primary");
    expect(summary.textContent).not.toContain("续费 / 升级");
    expect(summary.textContent).toContain("权益长期有效");
    expect(summary.textContent).toContain("无需续费");
    // 点进去是只读对比：有说明，各付费档禁用
    await press(main, "查看套餐对比");
    const member = memberPage();
    expect(member.querySelector(".membership-legacy-note")!.textContent).toContain("不能回退");
    for (const tier of ["starter", "plus"]) {
      const btn = await selectPlan(member, tier);
      expect(btn.disabled).toBe(true);
    }
  });

  it("概览入口直达对应弹窗：兑换会员码 / 通知记录 / 订单记录 / 推荐有礼 / 会员详情", async () => {
    mockAll({ membership: paid("plus") });
    await openCloud();
    // 兑换会员码：打开会员中心并直接叠出兑换弹窗
    await clickIn(summaryCard(), "兑换会员码");
    expect(memberPage()).not.toBeNull();
    expect(topDialog().getAttribute("aria-label")).toBe("兑换会员码");
    await clickIn(topDialog(), "取消");
    await openCloud();
    // 订单记录：落订单 tab；推荐有礼：落推荐 tab；会员详情：落概览
    const orders = await openMembership("订单记录");
    expect(orders.querySelector('[aria-label="订单记录"]')).not.toBeNull();
    expect(orders.querySelector('[aria-label="套餐比较"]')).toBeNull();
    await openCloud();

    const referral = await openMembership("推荐有礼");
    expect(referral.querySelector('[aria-label="推荐有礼"]')).not.toBeNull();
    expect(referral.querySelector('[aria-label="套餐比较"]')).toBeNull();
    await openCloud();

    const overview = await openMembership("会员详情");
    expect(overview.querySelector('[aria-label="当前会员"]')).not.toBeNull();
    expect(overview.querySelector('[aria-label="套餐比较"]')).toBeNull();
  });

  it("从设置返回保留会员分区，再次选择同一分区回到顶部", async () => {
    mockAll({ membership: paid("plus") });
    await openCloud();
    const member = await openMembership("订单记录");
    const main = host.querySelector<HTMLElement>(".shell-main")!;
    main.scrollTop = 250;
    await clickIn(member, "订单与记录");
    expect(main.scrollTop).toBe(0);
    await press(host.querySelector<HTMLButtonElement>(".sidebar-settings-link"), "设置");
    expect(member.hidden).toBe(true);
    await press(host.querySelector<HTMLButtonElement>(".settings-back"), "返回");
    expect(member.hidden).toBe(false);
    expect(member.querySelector(".membership-orders")).not.toBeNull();
  });

  it("到期提醒条一键续费：摘要卡点「续费 1 个月」→ 打开会员中心并直接下当前档 1 个月订单", async () => {
    const soon = Math.floor(Date.now() / 1000) + 2 * 86_400;
    const expiring = paid("plus", { current_period_end: soon });
    mockAll({ membership: expiring });
    await openCloud();
    const warn = summaryCard().querySelector(".membership-expiring")!;
    await clickIn(warn, "续费 1 个月 ¥19.9");
    expect(calls("create_membership_order")).toHaveLength(1);
    expect(argsOf("create_membership_order")).toMatchObject({ tier: "plus", months: 1 });
    expect(memberPage()).not.toBeNull();
    expect(topDialog().getAttribute("aria-label")).toBe("订单支付");
    // 只下这一单：弹框内重渲染不会重复下单
    await settle();
    expect(calls("create_membership_order")).toHaveLength(1);
  });

  it("到期降级且超出上限时，摘要卡给出「选择保留任务」入口，点进会员中心页面再选", async () => {
    const expired = Math.floor(Date.now() / 1000) - 3600;
    const expiredStatus = status({
      tier: "free", name: "Free", subtitle: "免费版",
      current_period_end: expired, subscription_tier: null, subscription_source: null,
    });
    mockAll({ membership: expiredStatus });
    backend.membershipDowngrade = {
      tier: "free", tier_name: "Free（免费版）", limit_tasks: 1, cloud_tasks: 3,
      will_pause: 2, paused_now: 2, over_limit: true,
      current_period_end: null, expired_at: expired, keep_until: expired + 30 * 86_400, within_keep_window: true,
      tasks: [
        { local_id: "t0", name: "午后步数同步", kind: "zepp-step", device_id: 1, device_name: "桌面电脑", enabled: true, keep: false, paused: false, kept: true },
        { local_id: "t1", name: "早安打卡", kind: "site-checkin", device_id: 1, device_name: "桌面电脑", enabled: true, keep: false, paused: true, kept: false },
      ],
    };
    await openCloud();
    const summary = summaryCard();
    expect(summary.textContent).toContain("选择保留任务");
    expect(summary.textContent).not.toContain("到期后保留哪些云端任务？");
    await clickIn(summary, "选择保留任务");
    const member = memberPage();
    expect(member.textContent).toContain("到期后保留哪些云端任务？");
    expect(member.querySelector('[aria-label="到期降级与保留项"]')).not.toBeNull();
  });

  it("到期后托管额度为零时，不显示不可用的保留选项", async () => {
    const expired = Math.floor(Date.now() / 1000) - 3600;
    mockAll({ membership: status({
      tier: "free", name: "Free", subtitle: "免费版",
      current_period_end: expired, subscription_tier: null, subscription_source: null,
      trial: { state: "expired", days: 7, tasks: 3, accounts: 3, runs: 15, ai: 10, ends_at: expired },
    }) });
    backend.membershipDowngrade = {
      tier: "free", tier_name: "Free（免费版）", limit_tasks: 0, cloud_tasks: 1,
      will_pause: 1, paused_now: 1, over_limit: true, current_period_end: null,
      expired_at: expired, keep_until: expired + 30 * 86_400, within_keep_window: true, tasks: [],
    };
    await openCloud();
    expect(summaryCard().textContent).toContain("选择套餐续费");
    expect(summaryCard().textContent).not.toContain("选择保留任务");
    const member = await openMembership("会员详情");
    expect(member.textContent).toContain("会员已到期");
    expect(member.querySelector('[aria-label="到期降级与保留项"]')).toBeNull();
  });
});

// 保留未使用导入的引用，防止 mock 重置后被 eslint 判未用
void mocks;
void act;
void settle;
void answer;
