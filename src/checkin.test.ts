import { describe, expect, it } from "vitest";
import type { CheckinOutcome, SiteCheckinTask, SiteConnection, SiteTemplate } from "./api";
import {
  checkinAuth,
  checkinLabel,
  checkinMessage,
  checkinTone,
  cloudBlockReason,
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
    cloud: false,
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
    cloud: false,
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

describe("能不能由云端执行", () => {
  /** New API 一族的站点：有独立的签到接口，能回查状态 */
  const relay: SiteTemplate = {
    id: "custom:relay.example",
    version: 1,
    label: "Relay",
    origin: "https://relay.example",
    action: { Click: { status: { api: "/api/user/self" } } },
    methods: [],
  };

  it("刷步：云端只放得下一份账号，必须恰好有一个启用的", () => {
    expect(cloudBlockReason(zeppTask(), 1, [])).toBeNull();
    expect(cloudBlockReason(zeppTask(), 0, [])).toBe(
      "云端刷步目前只支持单个启用的账号（当前启用了 0 个）",
    );
    expect(cloudBlockReason(zeppTask(), 2, [])).toBe(
      "云端刷步目前只支持单个启用的账号（当前启用了 2 个）",
    );
  });

  it("靠「退出后重新登录」签到的站点：云端没有浏览器，做不了", () => {
    const agentrouter: SiteTemplate = {
      ...relay,
      id: "agentrouter.daily-login",
      label: "AgentRouter",
      action: { Relogin: {} },
    };
    expect(cloudBlockReason(checkinTask(), 0, [agentrouter])).toBe(
      "「AgentRouter」靠「退出后重新登录」签到，必须在浏览器里完成，暂不支持由云端执行",
    );
  });

  it("有独立签到接口并能回查状态的站点可以；状态接口是空的、或者找不到模板，都不行", () => {
    expect(cloudBlockReason(checkinTask({ template: relay.id }), 0, [relay])).toBeNull();
    const noStatus: SiteTemplate = { ...relay, action: { Click: { status: { api: "  " } } } };
    expect(cloudBlockReason(checkinTask({ template: relay.id }), 0, [noStatus])).toBe(
      "「Relay」没有签到状态查询接口，云端无法确认结果，暂不支持由云端执行",
    );
    expect(cloudBlockReason(checkinTask({ template: "gone" }), 0, [relay])).toBe(
      "找不到「AgentRouter 签到」的签到模板，无法由云端执行",
    );
  });

  it("由云端执行的任务不在这台电脑上跑，「执行」按钮说明原因", () => {
    const cloudZepp = { ...zeppTask(), cloud: true };
    expect(taskCanRun(cloudZepp, 1, [])).toBe(false);
    expect(runBlockReason(cloudZepp, 1, [])).toBe("这个任务由云端执行，不会在这台电脑上运行");
    const cloudCheckin = checkinTask({ cloud: true });
    expect(taskCanRun(cloudCheckin, 0, [conn()])).toBe(false);
    expect(runBlockReason(cloudCheckin, 0, [conn()])).toBe("这个任务由云端执行，不会在这台电脑上运行");
    // 暂停的任务照旧不必解释
    expect(runBlockReason({ ...zeppTask(false), cloud: true }, 1, [])).toBeNull();
  });
});
