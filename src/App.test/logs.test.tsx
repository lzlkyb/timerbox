import { describe, expect, it } from "vitest";
import type { CheckinResult, RunRecord } from "../api";
import { backend, click, host, mount, setupAppTest, signed } from "./harness";

setupAppTest();

describe("执行日志里的余额与限流提示", () => {
  function record(checkin: CheckinResult): RunRecord {
    return {
      id: "r1",
      time: "2026-12-12 09:00:01",
      trigger: "定时",
      task_id: "site-checkin",
      task_name: "AgentRouter 签到",
      results: [],
      success: 0,
      failed: 1,
      checkin,
    };
  }

  it("读到余额就折成美元，站点给了 Retry-After 就写明至少等多久", async () => {
    backend.logs = [
      record({
        ...signed,
        outcome: { code: "retryable", detail: "站点限流了签到请求（HTTP 429），稍后重试" },
        // 只读到了签到前的余额：照样显示，不去推「这次赚了多少」
        balance: { before: { quota: 250_000, per_unit: 500_000 }, after: null },
        retry_after: 120,
      }),
    ];
    await mount();
    await click("执行日志");

    const note = host.querySelector(".log-note")?.textContent ?? "";
    expect(note).toContain("余额 $0.50");
    expect(note).toContain("站点要求至少等 2 分钟");
  });

  it("没读到余额、也没有限流时不显示提示", async () => {
    backend.logs = [record(signed)];
    await mount();
    await click("执行日志");

    expect(host.querySelector(".log-note")).toBeNull();
  });
});
