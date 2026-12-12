import { describe, expect, it } from "vitest";
import type { CheckinOutcome, SiteCheckinTask, SiteConnection } from "./api";
import {
  checkinAuth,
  checkinLabel,
  checkinMessage,
  checkinTone,
  runBlockReason,
  taskCanRun,
} from "./checkin";

function conn(over: Partial<SiteConnection> = {}): SiteConnection {
  return {
    id: "c1",
    template: "agentrouter.daily-login",
    login_method: "github",
    account_label: "ab***wxyz",
    auth_state: "ok",
    paused_tasks: [],
    ...over,
  };
}

function checkinTask(over: Partial<SiteCheckinTask> = {}): SiteCheckinTask {
  return {
    id: "site-checkin",
    name: "AgentRouter 签到",
    enabled: true,
    schedule: { times: ["09:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 },
    kind: "site-checkin",
    template: "agentrouter.daily-login",
    connection: "c1",
    ...over,
  };
}

function zeppTask(enabled = true) {
  return {
    id: "zepp-step",
    name: "刷步",
    enabled,
    schedule: { times: ["08:30"], weekdays: [0], jitter_mins: 0 },
    kind: "zepp-step" as const,
    min_step: 0,
    max_step: 10000,
    verify: true,
  };
}

describe("签到结论的展示", () => {
  it("每种结论都取自己的原因字段，拼成整句", () => {
    const cases: [CheckinOutcome, string][] = [
      [{ code: "checked-in", receipt: "checked_in=true" }, "签到成功 · checked_in=true"],
      [{ code: "already-checked-in", evidence: "站点返回「今日已签到」" }, "已签到 · 站点返回「今日已签到」"],
      [{ code: "unconfirmed", detail: "只返回登录成功" }, "签到待确认 · 只返回登录成功"],
      [{ code: "skipped", reason: "今天已处理过" }, "已跳过 · 今天已处理过"],
      [{ code: "needs-verification", detail: "回执丢失" }, "结果待核实 · 回执丢失"],
      [{ code: "needs-auth", reason: "GitHub 要求二次验证" }, "需要重新授权 · GitHub 要求二次验证"],
      [{ code: "site-rejected", detail: "登录按钮没了" }, "站点异常 · 登录按钮没了"],
      [{ code: "refused", detail: "签到接口返回 success=false" }, "站点拒绝 · 签到接口返回 success=false"],
      [{ code: "retryable", detail: "退出接口 500" }, "失败，稍后重试 · 退出接口 500"],
    ];
    for (const [outcome, message] of cases) {
      expect(checkinMessage(outcome)).toBe(message);
    }
  });

  it("色调与后端口径一致：待确认与已跳过不算失败", () => {
    expect(checkinTone({ code: "checked-in", receipt: "" })).toBe("ok");
    expect(checkinTone({ code: "already-checked-in", evidence: "" })).toBe("ok");
    expect(checkinTone({ code: "unconfirmed", detail: "" })).toBe("muted");
    expect(checkinTone({ code: "skipped", reason: "" })).toBe("muted");
    expect(checkinTone({ code: "needs-auth", reason: "" })).toBe("warn");
    expect(checkinTone({ code: "needs-verification", detail: "" })).toBe("warn");
    expect(checkinTone({ code: "site-rejected", detail: "" })).toBe("warn");
    // 站点明确拒绝：是失败，要让人看见
    expect(checkinTone({ code: "refused", detail: "" })).toBe("warn");
    expect(checkinTone({ code: "retryable", detail: "" })).toBe("warn");
  });

  it("短结论覆盖全部判别值，不会落到 undefined", () => {
    const codes: CheckinOutcome["code"][] = [
      "checked-in", "already-checked-in", "unconfirmed", "skipped",
      "needs-verification", "needs-auth", "site-rejected", "refused", "retryable",
    ];
    for (const code of codes) {
      expect(checkinLabel({ code, receipt: "", evidence: "", detail: "", reason: "" } as CheckinOutcome)).toBeTruthy();
    }
  });
});

describe("签到任务的授权状态", () => {
  it("授权记录不存在：待绑定（从未绑定，或已解绑）", () => {
    expect(checkinAuth(checkinTask(), [])).toEqual({ state: "unbound" });
    expect(checkinAuth(checkinTask({ connection: "gone" }), [conn()])).toEqual({ state: "unbound" });
  });

  it("授权被标记失效，或任务正因该授权被暂停：需要重新授权", () => {
    const stale = conn({ auth_state: "needs-auth" });
    expect(checkinAuth(checkinTask(), [stale])).toEqual({ state: "reauth", connection: stale });
    // 授权状态已恢复但任务还在暂停清单里：同样要引导去重新授权
    const paused = conn({ paused_tasks: ["site-checkin"] });
    expect(checkinAuth(checkinTask(), [paused])).toEqual({ state: "reauth", connection: paused });
  });

  it("授权正常：已绑定", () => {
    const ok = conn();
    expect(checkinAuth(checkinTask(), [ok])).toEqual({ state: "bound", connection: ok });
  });
});

describe("执行按钮的可用性", () => {
  it("刷步看启用的 Zepp 账号，与加签到之前一致", () => {
    expect(taskCanRun(zeppTask(), 0, [])).toBe(false);
    expect(runBlockReason(zeppTask(), 0, [])).toBe("先添加并启用账号");
    expect(taskCanRun(zeppTask(), 1, [])).toBe(true);
    expect(runBlockReason(zeppTask(), 1, [])).toBeNull();
  });

  it("签到看站点授权，与有没有 Zepp 账号无关", () => {
    const task = checkinTask();
    expect(taskCanRun(task, 0, [conn()])).toBe(true);
    expect(taskCanRun(task, 5, [])).toBe(false);
    expect(runBlockReason(task, 5, [])).toBe("先绑定站点账号");
    const stale = [conn({ auth_state: "needs-auth" })];
    expect(taskCanRun(task, 5, stale)).toBe(false);
    expect(runBlockReason(task, 5, stale)).toBe("重新授权后才能执行");
  });

  it("已暂停的任务一律不可执行，也不必解释原因", () => {
    expect(taskCanRun(zeppTask(false), 1, [])).toBe(false);
    expect(runBlockReason(zeppTask(false), 0, [])).toBeNull();
    const paused = checkinTask({ enabled: false });
    expect(taskCanRun(paused, 1, [conn()])).toBe(false);
    expect(runBlockReason(paused, 1, [])).toBeNull();
  });
});
