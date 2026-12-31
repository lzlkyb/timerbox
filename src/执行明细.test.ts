import { describe, expect, it } from "vitest";
import { balanceText, zeppDeviceStatus } from "./执行明细";
import type { CheckinResult, RunRecord } from "./api";

const result: CheckinResult = {
  site: "AgentRouter", template_id: "agentrouter-audit-checkin", template_version: 1,
  adapter_version: "test", login_method: "api", account: "主号", business_day: "2026-12-12",
  elapsed_ms: 10, outcome: { code: "already-checked-in", evidence: "已核实流水" },
  balance: { today_usd: 25.5, after: { quota: 15250000, per_unit: 500000 } },
};

describe("AgentRouter 到账显示", () => {
  it("仅在执行详情显示核实过的统计，缺少累计时不补零", () => {
    const balance = { ...result.balance, month_usd: 51, ledger_usd: 75.55 };
    const row = { ...result, balance };
    expect(balanceText(row)).toBe(balanceText(result));
    expect(balanceText(row, true)).toBe("今日签到到账 $25.50 · 本月签到 $51.00 · 可查流水累计 $75.55 · 剩余 $30.50");
    expect(balanceText({ ...row, balance: { ...balance, ledger_usd: null } }, true)).not.toContain("累计");
  });
  it("重复查询只显示当日到账和剩余，不记作本次领取", () => {
    expect(balanceText(result)).toBe("今日签到到账 $25.50 · 剩余 $30.50");
  });
  it("余额上涨和登录回执都不能替代流水", () => {
    const browser: CheckinResult = {
      ...result, template_id: "agentrouter.daily-login", outcome: { code: "checked-in", receipt: "旧版登录回执" },
      balance: { before: { quota: 5000000, per_unit: 500000 }, after: result.balance?.after },
    };
    expect(balanceText(browser, true)).toBe("执行前余额 $10.00 · 余额净增 $20.50 · 剩余 $30.50");
    expect(balanceText({ ...result, outcome: { code: "unconfirmed", detail: "待核实" } })).toBe("剩余 $30.50");
  });
});

it("星驰余额按原生额度展示，保留小数且不误报未获取", () => {
  const star = { ...result, template_id: "xingchi-checkin", outcome: { code: "checked-in" as const, receipt: "OK" },
    balance: { remaining_quota: 3292.0557516, reward: { amount: 300, unit: "额度" as const } } };
  expect(balanceText(star, true)).toBe("获得 300 额度 · 剩余 3,292.06 额度");
  expect(balanceText({ ...star, balance: { ...star.balance, remaining_quota: -1 } }, true)).toContain("余额未获取");
});

describe("魔搭魔粒到账显示", () => {
  const signed: CheckinResult = {
    site: "魔搭 ModelScope", template_id: "modelscope-checkin", template_version: 1,
    adapter_version: "test", login_method: "访问令牌", account: "lzl", business_day: "2026-12-21",
    elapsed_ms: 196, outcome: { code: "already-checked-in", evidence: "已确认今日签到" },
    balance: { reward: { amount: 200, unit: "魔粒" } },
  };

  it("已签到也显示今日到账的魔粒", () => {
    expect(balanceText(signed)).toBe("今日签到到账 200 魔粒");
  });

  it("本次领取仍用「获得」措辞", () => {
    const claimed: CheckinResult = {
      ...signed, outcome: { code: "checked-in", receipt: "已确认今日签到" },
    };
    expect(balanceText(claimed)).toBe("获得 200 魔粒");
  });
});

describe("刷步设备状态", () => {
  const record = (message: string, device: string): Pick<RunRecord, "results"> => ({
    results: [{ user: "138***1111", success: true, step: 100, cloud_step: 100, device, message, elapsed_ms: 1, from_cache: true }],
  });

  it("本地回执带设备名时识别已绑定与本次自动绑定", () => {
    expect(zeppDeviceStatus(record("写入 100 步 [success] · 已自动绑定测试设备", "小米手环 2")))
      .toEqual({ state: "bound", device: "小米手环 2", autoBound: true });
    expect(zeppDeviceStatus(record("写入 100 步 [success]", "小米手环 2")))
      .toEqual({ state: "bound", device: "小米手环 2", autoBound: false });
  });

  it("未绑定设备与没有回执分开表达，不猜", () => {
    expect(zeppDeviceStatus(record("账号未绑定任何设备，且已关闭自动绑定测试设备", "")))
      .toEqual({ state: "unbound" });
    expect(zeppDeviceStatus(undefined)).toEqual({ state: "unknown" });
  });

  it("云端回执从 detail 文案里解析设备名", () => {
    expect(zeppDeviceStatus(undefined, "写入 100 步 · 设备 小米手环 2（已自动绑定测试设备） · 回读校验通过"))
      .toEqual({ state: "bound", device: "小米手环 2", autoBound: true });
    expect(zeppDeviceStatus(undefined, "写入 100 步 · 设备 小米手环 2 · 回读校验通过"))
      .toEqual({ state: "bound", device: "小米手环 2", autoBound: false });
    expect(zeppDeviceStatus(undefined, "账号未绑定任何设备，且已关闭自动绑定测试设备"))
      .toEqual({ state: "unbound" });
  });
});
