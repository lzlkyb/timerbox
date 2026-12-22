import { describe, expect, it } from "vitest";
import { balanceText, latestRuns, runSummary, stepText } from "../执行明细";
import type { AccountResult, CheckinResult, RunRecord } from "../api";
import { backend, click, host, mount, press, setupAppTest, signed } from "./harness";

setupAppTest();

describe("执行日志里的余额与限流提示", () => {
  it("把云端系统异常作为可展开的云端日志展示，并可按失败筛选", async () => {
    backend.logs = [{
      id: "cloud-event-1", time: "2026-12-22 09:00:00", trigger: "云端系统",
      task_id: "", task_name: "云端系统事件", results: [], success: 0, failed: 1,
      system_event: { level: "error", category: "控制台刷新失败", detail: "请求超时，请检查网络" },
    }];
    await mount();
    await click("执行日志");
    expect(host.textContent).toContain("云端异常");
    expect(host.textContent).toContain("控制台刷新失败");
    await click("筛选");
    await click("失败 1");
    expect(host.textContent).toContain("请求超时，请检查网络");
  });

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

  it("只有前值就标明执行前余额，站点给了 Retry-After 就写明至少等多久", async () => {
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
    expect(note).toContain("执行前余额 $0.50");
    expect(note).toContain("站点要求至少等 2 分钟");
  });

  it("美元金额统一保留两位小数，不显示微单位尾差", () => {
    const agent: CheckinResult = {
      ...signed,
      template_id: "agentrouter-audit-checkin",
      outcome: { code: "checked-in", receipt: "签到成功" },
      balance: {
        today_usd: 0.123456, month_usd: 25.859, ledger_usd: 8,
        after: { quota: 3_000_000, per_unit: 500_000 }, after_at: "2026-12-18 09:00:00",
      },
    };
    const text = balanceText(agent, true);
    expect(text).toContain("今日签到到账 $0.12");
    expect(text).toContain("本月签到 $25.86");
    expect(text).toContain("可查流水累计 $8.00");
    expect(text).toContain("剩余 $6.00");
    expect(text).not.toContain("0.123456");
  });

  it("未提供数值时如实标明未知", async () => {
    backend.logs = [record(signed)];
    await mount();
    await click("执行日志");

    expect(host.querySelector(".log-note")?.textContent).toContain("奖励数额未知");
  });
});

const row: AccountResult = {
  user: "138***1234", success: true, step: 12000, cloud_step: 12000, device: "", elapsed_ms: 1,
  from_cache: false, message: "已校验",
  reading: { business_day: "2026-12-12", before: 8400, before_at: "2026-12-12 08:55:00", after_at: "2026-12-12 08:56:00" },
};
const log: RunRecord = { id: "latest", task_id: "zepp-step", task_name: "刷步", time: "2026-12-12 08:56:00", trigger: "云端", results: [row], success: 1, failed: 0 };

it("同一天的两次写入各用自己的前值，跨日与旧日志不猜增量", () => {
  expect(stepText(row)).toContain("本次净增 3,600 步");
  expect(stepText({ ...row, step: 13000, cloud_step: 13000, reading: { ...row.reading!, before: 12000 } })).toContain("本次净增 1,000 步");
  expect(stepText({ ...row, reading: { ...row.reading!, after_at: "2026-12-13 00:00:00" } })).not.toContain("净增");
  expect(stepText({ ...row, reading: undefined })).not.toContain("净增");
  expect(stepText({ ...row, cloud_step: null })).toBe("已提交 12,000 步 · 未校验");
  expect(stepText({ ...row, cloud_step: 0, success: false })).toContain("回读不符");
  expect(stepText({ ...row, reading: { ...row.reading!, before: null, before_error: true } }, true)).toContain("前值读取失败");
});

it("奖励与余额净变化分开，已签、手工确认与待核实不计奖励", () => {
  const standard = { ...signed, template_id: "newapi.daily-checkin" };
  const balance = { before: { quota: 2000, per_unit: 1 }, after: { quota: 2400, per_unit: 1 }, reward: { amount: 500, unit: "额度" as const } };
  const result = { ...standard, balance };
  const full = balanceText(result, true);
  expect(full).toContain("获得 500 额度");
  expect(full).toContain("余额净增 400 额度");
  expect(full).toContain("剩余 2,400 额度");
  expect(balanceText({ ...standard, balance: { ...balance, after: { quota: 0, per_unit: 1 } } }, true)).toContain("余额净减 2,000 额度 · 剩余 0 额度");
  expect(balanceText({ ...standard, balance: { ...balance, after: { quota: 10, per_unit: 2 } } }, true)).not.toContain("净减");
  expect(balanceText({ ...standard, balance: { reward: { amount: 0.000001, unit: "积分" } } })).toBe("获得 0.000001 积分");
  expect(balanceText({ ...standard, balance: { delayed: true } })).toBe("积分延迟到账");
  // WorkBuddy 积分余额：只有积分、没有额度时也能读出剩余积分与读取时间
  const credits = { credits: { remaining: 1234.5, at: "2026-12-17 09:00:00" } };
  const already = { ...standard, outcome: { code: "already-checked-in" as const, evidence: "已签" } };
  expect(balanceText({ ...already, balance: credits })).toBe("剩余 1,234.5 积分");
  expect(balanceText({ ...already, balance: credits }, true)).toContain("剩余 1,234.5 积分（2026-12-17 09:00:00）");
  // 积分余额是浮点求和，最多两位小数并与官方一致，不暴露浮点尾差
  expect(balanceText({ ...already, balance: { credits: { remaining: 595.32000656, at: "2026-12-18 09:00:00" } } })).toBe("剩余 595.32 积分");
  expect(balanceText({ ...already, balance: { credits: { remaining: 3476.41000015, at: "2026-12-18 09:00:00" } } })).toBe("剩余 3,476.41 积分");
  expect(balanceText({ ...already, balance: { credits: { remaining: 100, at: "2026-12-18 09:00:00" } } })).toBe("剩余 100 积分");
  expect(balanceText({ ...already, balance: { credits: { remaining: 99.999, at: "2026-12-18 09:00:00" } } })).toBe("剩余 100 积分");
  for (const outcome of [{ code: "already-checked-in", evidence: "已签" }, { code: "user-confirmed", detail: "手动" }, { code: "needs-verification", detail: "核实" }] as const) {
    expect(balanceText({ ...result, outcome }, true)).not.toContain("获得");
  }
});

it("补拉旧记录不会覆盖新记录，多账号只汇总状态", () => {
  const old = { ...log, time: "2026-12-11 08:56:00", id: "old" };
  const result = latestRuns([old, log, { ...old, task_id: "b" }]);
  expect(result.byTask.get("zepp-step")).toBe(log);
  expect(result.byTask.get("b")?.id).toBe("old");
  expect(runSummary({ ...log, results: [row, { ...row, user: "b***y", success: false }], failed: 1 })).toBe("成功 1 · 失败 1");
});

it("重启后任务卡和首页从日志展示数字，点卡片进入对应日志", async () => {
  backend.logs = [log];
  await mount();
  const button = host.querySelector<HTMLButtonElement>(".task-result");
  expect(button?.textContent).toContain("本次净增 3,600 步");
  await press(button, "查看明细");
  expect(host.querySelector(".drawer-result")?.textContent).toContain("12,000 步");
  await click("查看执行日志");
  expect(host.querySelector("#view-logs")?.hasAttribute("hidden")).toBe(false);
  expect(host.querySelector("#run-latest")?.textContent).toContain("执行前 8,400 步");
});

it("执行日志页提供 CSV 与 JSON 导出按钮", async () => {
  backend.logs = [log];
  await mount();
  await click("执行日志");
  const section = host.querySelector("#view-logs")!;
  const labels = [...section.querySelectorAll<HTMLButtonElement>(".page-head button")].map((b) =>
    b.textContent?.trim(),
  );
  expect(labels).toContain("导出 CSV");
  expect(labels).toContain("导出 JSON");
  const csv = section.querySelector<HTMLButtonElement>('.page-head button[title*="CSV"]')!;
  expect(csv.disabled).toBe(false);
  expect(csv.getAttribute("title")).toContain("不含凭据");
});
