import { describe, expect, it } from "vitest";
import type { MembershipPlan } from "../api";
import { aiQuota, discountLabel, planDelta, priceTag } from "../App/views/membershipModel";

function plan(periods: MembershipPlan["periods"]): MembershipPlan {
  return {
    tier: "plus",
    name: "Plus",
    subtitle: "个人版",
    monthly_price_cents: 1990,
    max_tasks: 15,
    max_accounts: 30,
    max_devices: 4,
    daily_runs: 300,
    log_retention_days: 30,
    webhook: true,
    batch_create: true,
    ai_daily_limit: 200,
    sort_order: 2,
    periods,
  };
}

const plus = plan([
  { months: 1, price_cents: 1990, first_price_cents: 1290 },
  { months: 3, price_cents: 5670, first_price_cents: null },
]);

describe("priceTag 首购原价口径", () => {
  it("首购月付：折后价为应付，常规价为原价，并给出省额与折数", () => {
    expect(priceTag(plus, 1, true)).toEqual({
      amount: 1290,
      regular: 1990,
      promo: true,
      saving: 700,
      discountLabel: "6.5 折",
    });
  });

  it("首购已用：按常规价，不标促销", () => {
    expect(priceTag(plus, 1, false)).toEqual({
      amount: 1990,
      regular: 1990,
      promo: false,
      saving: 0,
      discountLabel: null,
    });
  });

  it("季付没有首购价：即使首购资格可用也不标促销", () => {
    expect(priceTag(plus, 3, true)).toEqual({
      amount: 5670,
      regular: 5670,
      promo: false,
      saving: 0,
      discountLabel: null,
    });
  });

  it("未配置的周期返回 null", () => {
    expect(priceTag(plus, 6, true)).toBeNull();
  });

  it("首购价不低于常规价时不标促销", () => {
    const same = plan([{ months: 1, price_cents: 1990, first_price_cents: 1990 }]);
    expect(priceTag(same, 1, true)).toMatchObject({
      amount: 1990,
      regular: 1990,
      promo: false,
      saving: 0,
      discountLabel: null,
    });
    const higher = plan([{ months: 1, price_cents: 1990, first_price_cents: 2490 }]);
    expect(priceTag(higher, 1, true)).toMatchObject({
      regular: 1990,
      promo: false,
      saving: 0,
      discountLabel: null,
    });
  });
});

describe("discountLabel 折扣文案", () => {
  it("保留一位小数，整数去掉 .0", () => {
    expect(discountLabel(690, 990)).toBe("7 折");
    expect(discountLabel(1290, 1990)).toBe("6.5 折");
  });

  it("四舍五入到 10 折时不写折数", () => {
    expect(discountLabel(9950, 10000)).toBeNull();
    expect(discountLabel(9900, 10000)).toBe("9.9 折");
    expect(discountLabel(10000, 10000)).toBeNull();
  });

  it("非法金额返回 null", () => {
    expect(discountLabel(0, 1000)).toBeNull();
    expect(discountLabel(100, 0)).toBeNull();
  });
});

describe("aiQuota 云端 AI 每日次数", () => {
  it("正数返回次数；缺省、0 与未定义套餐返回 null", () => {
    expect(aiQuota(plan([]))).toBe(200);
    expect(aiQuota({ ...plan([]), ai_daily_limit: 0 })).toBeNull();
    expect(aiQuota({ ...plan([]), ai_daily_limit: undefined })).toBeNull();
    expect(aiQuota(undefined)).toBeNull();
  });
});

describe("planDelta 纳入云端 AI 差值", () => {
  const starter: MembershipPlan = {
    ...plan([]),
    tier: "starter",
    name: "Starter",
    max_tasks: 5,
    max_accounts: 10,
    daily_runs: 100,
    ai_daily_limit: 80,
  };

  it("全面升级：AI 次数并入多出来的项", () => {
    expect(planDelta(plus, starter)).toBe("比当前多 10 个任务、20 个账号、每日 200 次、AI 120 次/日");
  });

  it("全面降级：AI 次数并入少掉的项", () => {
    expect(planDelta(starter, plus)).toBe("比当前少 10 个任务、20 个账号、每日 200 次、AI 120 次/日");
  });

  it("只有 AI 次数不同也给出差值", () => {
    const more = { ...plus, tier: "pro", name: "Pro", ai_daily_limit: 400 };
    expect(planDelta(more, plus)).toBe("比当前多 AI 200 次/日");
  });

  it("旧云端缺少 AI 字段时不比较 AI", () => {
    const oldPlus = { ...plus, ai_daily_limit: undefined };
    const oldStarter = { ...starter, ai_daily_limit: undefined };
    expect(planDelta(oldPlus, oldStarter)).toBe("比当前多 10 个任务、20 个账号、每日 200 次");
  });
});
