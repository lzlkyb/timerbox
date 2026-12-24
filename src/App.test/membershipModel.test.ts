import { describe, expect, it } from "vitest";
import type { MembershipPlan } from "../api";
import { discountLabel, priceTag } from "../App/views/membershipModel";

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
