import { act } from "react";
import { describe, expect, it } from "vitest";
import type { AdminReferralOverview, CloudAdminOverview, CloudMeta, MembershipPlan, MembershipStatus, ReferralSummary } from "../api";
import {
  answer,
  argsOf,
  backend,
  calls,
  cloudState,
  config,
  host,
  mocks,
  mount,
  press,
  setupAppTest,
  settle,
  type,
} from "./harness";

setupAppTest();

const cloudMeta: CloudMeta = {
  service: "timerbox-cloud", version: "0.8.9", api_version: 1, snapshot_schema: 3,
  registration: "open", revision: "abc1234", built_at: "2026-12-15T01:02:03Z",
};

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

function referralSummary(over: Partial<ReferralSummary> = {}): ReferralSummary {
  return {
    enabled: true,
    eligible: true,
    reason: "",
    flagged: false,
    flag_reason: "",
    appealed_at: 0,
    appeal_note: "",
    code: null,
    link: null,
    rule: { version: "v1", tier: "starter", tier_name: "Starter", days: 7, monthly_limit: 5, month_timezone: "Asia/Shanghai" },
    stats: { invited: 0, pending: 0, achieved: 0, rewarded: 0, rewarded_this_month: 0, remaining_this_month: 5, total_reward_days: 0 },
    relations: [],
    month_start: 1_799_000_000,
    month_end: 1_801_000_000,
    ...over,
  };
}

function adminOverview(over: Partial<CloudAdminOverview> = {}): CloudAdminOverview {
  return {
    registration: "invite",
    smtp_configured: false,
    key_version: 1,
    membership_enabled: true,
    tenants: [
      { id: 1, email: "admin@example.com", is_admin: true, status: "active", created_at: 1_700_000_000, plan: "free", tier: "free" },
      { id: 2, email: "old@mail.test", is_admin: false, status: "active", created_at: 1_700_000_100, plan: "free", tier: "free" },
    ],
    sites: [],
    audit: [],
    business: {
      active_paid: 0, legacy: 0, new_paid_30d: 0, paid_30d_cents: 0, refunds_30d_cents: 0, refunds_30d: 0,
      expiring_7d: 0, unmatched_pending: 0, paid_subs: 0, plan_counts: [], window_days: 30,
    },
    launch_gift: { batch_key: "launch_gift_2026", cutoff: null, granted: 0, failed: 0, last_at: null },
    ...over,
  };
}

function adminReferrals(): AdminReferralOverview {
  return {
    rule: { version: "v1", tier: "starter", tier_name: "Starter", days: 7, monthly_limit: 5, same_ip_hint_count: 3 },
    stats: { total: 1, pending: 0, achieved: 1, granted: 1, limit_reached: 0, blocked: 0, revoked: 0, total_reward_days: 7 },
    relations: [
      {
        id: 7, inviter_id: 2, inviter: "old@mail.test", invitee_id: 9, invitee: "new@mail.test",
        status: "achieved", achievement_by: "device", achieved_at: 1_800_000_000,
        reward_tier: "starter", reward_days: 7, monthly_limit: 5, reward_status: "granted",
        reward_start_at: 1_800_000_000, reward_end_at: 1_800_604_800,
        risk_status: "clean", risk_reason: "", rule_version: "v1", created_at: 1_799_999_000,
        signup_ip_hint: false, same_ip_count: 1,
      },
    ],
    flags: [],
  };
}

async function openCloud() {
  await mount();
  const entry = host.querySelector<HTMLButtonElement>(".cloud-entry");
  expect(entry).not.toBeNull();
  await press(entry, "云端");
}

async function clickIn(root: ParentNode, text: string) {
  const button = [...root.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.textContent?.trim() === text,
  );
  expect(button, `找不到按钮：${text}`).toBeDefined();
  await press(button, text);
}

describe("推荐有礼（会员中心）", () => {
  it("未生成推荐码时可生成并展示推荐码、链接与规则说明", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "old@mail.test", device_id: 1 });
    backend.cloudDashboard = {
      email: "old@mail.test", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: status(), unread_notices: 0,
    };
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.referralSummary = referralSummary();
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "推荐有礼");
    const box = host.querySelector(".membership-referral")!;
    expect(box.textContent).toContain("推荐有礼");
    expect(box.textContent).toContain("生成我的推荐码");
    expect(box.textContent).toContain("活动规则");
    expect(box.textContent).toContain("7 天 Starter");
    expect(box.textContent).toContain("每自然月最多奖励 5 人");
    expect(box.textContent).toContain("首次成功绑定设备或完成一次云端任务");
    expect(box.textContent).toContain("邀请流程");
    expect(box.textContent).toContain("奖励归邀请人");
    // 生成推荐码
    await clickIn(box, "生成我的推荐码");
    expect(calls("create_referral_code")).toHaveLength(1);
    expect(box.textContent).toContain("REFCODE1");
    expect(box.textContent).toContain("https://cloud.example.test/register?ref=REFCODE1");
  });

  it("展示推荐进度、已达成关系与奖励发放区间", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "old@mail.test", device_id: 1 });
    backend.cloudDashboard = {
      email: "old@mail.test", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: status(), unread_notices: 0,
    };
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.referralSummary = referralSummary({
      code: "ABCD2345",
      link: "https://cloud.example.test/register?ref=ABCD2345",
      stats: { invited: 3, pending: 1, achieved: 2, rewarded: 1, rewarded_this_month: 1, remaining_this_month: 4, total_reward_days: 14 },
      relations: [
        {
          id: 11, invitee: "n***@mail.test", status: "achieved", achievement_by: "device", achieved_at: 1_800_000_000,
          reward_tier: "starter", reward_days: 7, monthly_limit: 5, reward_status: "granted",
          reward_start_at: 1_800_000_000, reward_end_at: 1_800_604_800, risk_status: "clean", risk_reason: "",
          rule_version: "v1", created_at: 1_799_999_000,
        },
        {
          id: 12, invitee: "p***@mail.test", status: "achieved", achievement_by: "cloud_task", achieved_at: 1_800_001_000,
          reward_tier: "starter", reward_days: 7, monthly_limit: 5, reward_status: "limit_reached",
          reward_start_at: null, reward_end_at: null, risk_status: "clean", risk_reason: "",
          rule_version: "v1", created_at: 1_799_999_500,
        },
        {
          id: 13, invitee: "w***@mail.test", status: "pending", achievement_by: "", achieved_at: null,
          reward_tier: "starter", reward_days: 7, monthly_limit: 5, reward_status: "pending",
          reward_start_at: null, reward_end_at: null, risk_status: "clean", risk_reason: "",
          rule_version: "v1", created_at: 1_799_999_600,
        },
      ],
    });
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "推荐有礼");
    const box = host.querySelector(".membership-referral")!;
    expect(box.textContent).toContain("ABCD2345");
    expect(box.textContent).toContain("本月剩余可奖励人数");
    expect(box.textContent).toContain("累计获得会员天数");
    expect(box.textContent).toContain("已达成 · 已发放奖励");
    expect(box.textContent).toContain("本月奖励名额已满");
    expect(box.textContent).toContain("还可获得 4 人的奖励");
    expect(box.textContent).toContain("等待好友首次绑定设备或完成云端任务");
    expect(box.textContent).toContain("首次绑定设备");
    expect(box.textContent).toContain("完成云端任务");
    expect(box.textContent).toContain("14");
  });

  it("被限制参与时展示原因并可提交申诉", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "old@mail.test", device_id: 1 });
    backend.cloudDashboard = {
      email: "old@mail.test", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: status(), unread_notices: 0,
    };
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.referralSummary = referralSummary({
      eligible: false, flagged: true, flag_reason: "批量虚假推荐", reason: "账号已被限制参与推荐活动",
    });
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "推荐有礼");
    const box = host.querySelector(".membership-referral")!;
    expect(box.textContent).toContain("推荐活动参与受限");
    expect(box.textContent).toContain("批量虚假推荐");
    // 不填申诉说明：本地拦截
    await clickIn(box, "提交申诉");
    expect(calls("appeal_referral")).toHaveLength(0);
    expect(box.textContent).toContain("请填写申诉说明");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="推荐申诉说明"]')!, "好友是真实注册");
    await clickIn(box, "提交申诉");
    expect(calls("appeal_referral")).toHaveLength(1);
    expect(argsOf("appeal_referral").note).toBe("好友是真实注册");
    expect(box.textContent).toContain("提交申诉：好友是真实注册");
    expect(host.textContent).toContain("申诉已提交");
  });

  it("未开启推荐活动时展示说明且不显示生成入口", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "old@mail.test", device_id: 1 });
    backend.cloudDashboard = {
      email: "old@mail.test", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: status(), unread_notices: 0,
    };
    backend.membershipPlans = plans();
    backend.membershipStatus = status();
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    backend.referralSummary = referralSummary({ enabled: false });
    await openCloud();
    await clickIn(host.querySelector("#view-cloud")!, "推荐有礼");
    const box = host.querySelector(".membership-referral")!;
    expect(box.textContent).toContain("推荐活动尚未开启");
    expect(box.textContent).not.toContain("生成我的推荐码");
  });

  it("桌面端注册表单支持填写推荐码并随注册提交", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    mocks.invoke.mockImplementation((name: string, args: Record<string, unknown>) => {
      if (name === "test_cloud") return Promise.resolve({ ...cloudMeta, register_open: true });
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { host.querySelector<HTMLInputElement>('input[aria-label="由云端执行"]')!.click(); });
    await settle();

    await clickIn(host, "注册新账号");
    const card = host.querySelector(".cloud-login-card")!;
    expect(card.textContent).toContain("注册 TimerBox 云端账号");
    const refInput = card.querySelector<HTMLInputElement>('input[placeholder="好友分享的 8 位推荐码"]')!;
    expect(refInput).not.toBeNull();
    expect(card.textContent).toContain("不影响你的注册福利");
    await type(refInput, "abcd2345");
    expect(refInput.value).toBe("ABCD2345");
    await type(card.querySelector<HTMLInputElement>('input[type="email"]')!, "new@example.com");
    await clickIn(host, "发送验证码");
    await type(card.querySelector<HTMLInputElement>('input[placeholder="6 位数字"]')!, "112233");
    await type(card.querySelector<HTMLInputElement>('input[type="password"]')!, "password-123");
    const terms = card.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    await act(async () => { terms.click(); });
    await clickIn(host, "注册并继续");
    expect(argsOf("cloud_register")).toEqual({
      email: "new@example.com",
      code: "112233",
      password: "password-123",
      terms: true,
      referralCode: "ABCD2345",
    });
  });

  it("桌面端注册表单不填推荐码时不提交推荐码字段", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    mocks.invoke.mockImplementation((name: string, args: Record<string, unknown>) => {
      if (name === "test_cloud") return Promise.resolve({ ...cloudMeta, register_open: true });
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { host.querySelector<HTMLInputElement>('input[aria-label="由云端执行"]')!.click(); });
    await settle();
    await clickIn(host, "注册新账号");
    const card = host.querySelector(".cloud-login-card")!;
    await type(card.querySelector<HTMLInputElement>('input[type="email"]')!, "new@example.com");
    await clickIn(host, "发送验证码");
    await type(card.querySelector<HTMLInputElement>('input[placeholder="6 位数字"]')!, "112233");
    await type(card.querySelector<HTMLInputElement>('input[type="password"]')!, "password-123");
    await act(async () => { card.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(); });
    await clickIn(host, "注册并继续");
    expect(argsOf("cloud_register")).toEqual({
      email: "new@example.com",
      code: "112233",
      password: "password-123",
      terms: true,
    });
  });
});

describe("管理端推荐运营分区", () => {
  async function openAdminReferrals(over: Partial<AdminReferralOverview> = {}) {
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
    backend.adminReferrals = { ...adminReferrals(), ...over };
    await openCloud();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    const nav = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin-nav button")].find(
      (b) => b.textContent?.trim().startsWith("推荐运营"),
    );
    expect(nav, "管理导航里找不到分区：推荐运营").toBeDefined();
    await press(nav, "推荐运营");
    return host.querySelector("#cloud-admin-referrals")!;
  }

  it("展示推荐统计、规则与最近关系，可调整每月上限与天数", async () => {
    const box = await openAdminReferrals();
    expect(box.textContent).toContain("推荐运营");
    expect(box.textContent).toContain("old@mail.test → new@mail.test");
    expect(box.textContent).toContain("已发放");
    expect(box.textContent).toContain("累计奖励时长");
    // 非法上限本地拦截
    await type(box.querySelector<HTMLInputElement>('input[aria-label="推荐每月上限"]')!, "999");
    await clickIn(box, "保存推荐规则");
    expect(calls("admin_set_referral_rule")).toHaveLength(0);
    expect(host.textContent).toContain("每月奖励人数上限需在 0–50 之间");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="推荐每月上限"]')!, "3");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="推荐奖励天数"]')!, "10");
    await clickIn(box, "保存推荐规则");
    expect(calls("admin_set_referral_rule")).toHaveLength(1);
    expect(argsOf("admin_set_referral_rule")).toMatchObject({ monthlyLimit: 3, rewardDays: 10 });
    expect(host.textContent).toContain("推荐规则已更新：每月最多 3 人、每人 10 天");
  });

  it("撤销推荐奖励必须填写原因，成功后关系变为已撤销并进入风控名单", async () => {
    const box = await openAdminReferrals();
    await clickIn(box, "撤销奖励");
    expect(calls("admin_revoke_referral")).toHaveLength(0);
    expect(host.textContent).toContain("撤销推荐奖励必须填写原因");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="撤销推荐 7 原因"]')!, "虚假推荐");
    await clickIn(box, "撤销奖励");
    expect(calls("admin_revoke_referral")).toHaveLength(1);
    expect(argsOf("admin_revoke_referral")).toMatchObject({ id: 7, note: "虚假推荐" });
    expect(host.textContent).toContain("已撤销推荐关系 #7 的奖励");
  });

  it("限制邀请人参与必须填写原因，解除限制后从风控名单移除", async () => {
    const box = await openAdminReferrals();
    await clickIn(box, "限制邀请人");
    expect(calls("admin_flag_referral")).toHaveLength(0);
    expect(host.textContent).toContain("限制账号参与推荐活动必须填写原因");
    await type(box.querySelector<HTMLInputElement>('input[aria-label="推荐风控原因"]')!, "批量虚假推荐");
    await clickIn(box, "限制邀请人");
    expect(calls("admin_flag_referral")).toHaveLength(1);
    expect(argsOf("admin_flag_referral")).toMatchObject({ tenantId: 2, flagged: true, reason: "批量虚假推荐" });
    // 解除限制
    const flagBox = host.querySelector(".membership-referral-flag")!;
    expect(flagBox.textContent).toContain("批量虚假推荐");
    await clickIn(flagBox, "解除限制");
    expect(calls("admin_flag_referral")).toHaveLength(2);
    expect(argsOf("admin_flag_referral", 1)).toMatchObject({ tenantId: 2, flagged: false });
  });
});
