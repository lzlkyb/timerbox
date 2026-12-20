import { describe, expect, it } from "vitest";
import type { RunRecord } from "./api";
import { exportRuns, runsToCsv, runsToJson } from "./runExport";

const logs: RunRecord[] = [
  {
    id: "r1",
    time: "2026-12-20 08:00:00",
    trigger: "定时",
    task_id: "t1",
    task_name: "早安刷步",
    success: 1,
    failed: 0,
    results: [
      {
        user: "138****0000",
        success: true,
        step: 12000,
        cloud_step: null,
        device: "Mi Band 8",
        message: "写入成功, 已回读",
        elapsed_ms: 1234,
        from_cache: true,
      },
    ],
  },
  {
    id: "r2",
    time: "2026-12-20 09:00:00",
    trigger: "手动",
    task_id: "t2",
    task_name: "AgentRouter 签到",
    success: 0,
    failed: 0,
    results: [],
    checkin: {
      site: "agentrouter",
      template_id: "agentrouter-audit",
      template_version: 1,
      adapter_version: "1",
      login_method: "cookie",
      account: "用户***",
      business_day: "2026-12-20",
      outcome: { code: "already-checked-in", evidence: "今日已签到" },
      elapsed_ms: 800,
      retry_after: 120,
    },
  },
];

describe("运行记录导出", () => {
  it("CSV 含表头与行明细，且按 RFC4180 转义逗号/引号", () => {
    const csv = runsToCsv(logs);
    const lines = csv.trimEnd().split("\r\n");
    expect(lines).toHaveLength(3);
    expect(lines[0]).toContain("时间,任务,触发方式");
    expect(lines[1]).toContain("早安刷步");
    expect(lines[1]).toContain("138****0000");
    expect(lines[1]).toContain('"写入成功, 已回读"');
    expect(lines[2]).toContain("签到 · agentrouter");
    expect(lines[2]).toContain("今日已签到");
    expect(lines[2]).toContain("限流等待 120s");
  });

  it("CSV 防止表格公式注入", () => {
    const csv = runsToCsv([
      {
        ...logs[0],
        results: [{ ...logs[0].results[0], message: "=HYPERLINK(\"http://x\")" }],
      },
    ]);
    expect(csv).toContain("\"'=HYPERLINK(\"\"http://x\"\")\"");
  });

  it("JSON 只含白名单字段，不导出凭据/令牌/未知敏感字段", () => {
    const withExtra = {
      ...logs[0],
      token: "secret-token",
      password: "secret-password",
      results: [{ ...logs[0].results[0], cookie: "session=abc", headers: { Authorization: "Bearer x" } }],
    } as unknown as RunRecord;
    const json = runsToJson([withExtra]);
    const parsed = JSON.parse(json) as Array<Record<string, unknown>>;
    expect(parsed).toHaveLength(1);
    expect(parsed[0]).toMatchObject({ id: "r1", task_name: "早安刷步", success: 1 });
    expect(json).not.toContain("secret-token");
    expect(json).not.toContain("secret-password");
    expect(json).not.toContain("session=abc");
    expect(json).not.toContain("Bearer x");
    expect(json).not.toContain("from_cache");
    const results = parsed[0].results as Array<Record<string, unknown>>;
    expect(Object.keys(results[0]).sort()).toEqual([
      "cloud_step",
      "device",
      "elapsed_ms",
      "message",
      "skipped",
      "step",
      "success",
      "user",
    ]);
  });

  it("exportRuns 按格式分发", () => {
    expect(exportRuns(logs, "csv")).toBe(runsToCsv(logs));
    expect(exportRuns(logs, "json")).toBe(runsToJson(logs));
  });
});
