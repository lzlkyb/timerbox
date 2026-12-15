import { describe, expect, it } from "vitest";
import { balanceText } from "./执行明细";
import type { CheckinResult } from "./api";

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
    expect(balanceText(row, true)).toBe("今日签到到账 $25.5 · 本月签到 $51 · 可查流水累计 $75.55 · 剩余 $30.5");
    expect(balanceText({ ...row, balance: { ...balance, ledger_usd: null } }, true)).not.toContain("累计");
  });
  it("重复查询只显示当日到账和剩余，不记作本次领取", () => {
    expect(balanceText(result)).toBe("今日签到到账 $25.5 · 剩余 $30.5");
  });
  it("余额上涨和登录回执都不能替代流水", () => {
    const browser: CheckinResult = {
      ...result, template_id: "agentrouter.daily-login", outcome: { code: "checked-in", receipt: "旧版登录回执" },
      balance: { before: { quota: 5000000, per_unit: 500000 }, after: result.balance?.after },
    };
    expect(balanceText(browser, true)).toBe("执行前余额 $10 · 余额净增 $20.5 · 剩余 $30.5");
    expect(balanceText({ ...result, outcome: { code: "unconfirmed", detail: "待核实" } })).toBe("剩余 $30.5");
  });
});
