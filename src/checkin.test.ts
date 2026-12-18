import { describe, expect, it } from "vitest";
import type { Account, CheckinOutcome, SiteCheckinTask, SiteConnection, SiteTemplate, ZeppStepTask } from "./api";
import {
  checkinAuth,
  checkinLabel,
  checkinMessage,
  checkinTone,
  cloudBlockReason,
  runBlockReason,
  taskCanRun,
  zeppAccountLabel,
  zeppResultAccount,
} from "./checkin";
import { defaultStepSettings } from "./zeppPlan";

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

function account(over: Partial<Account> = {}): Account {
  return { id: "acc-1", user: "13800001111", password: "pw", enabled: true, ...over };
}

function zeppTask(over: Partial<ZeppStepTask> = {}): ZeppStepTask {
  return {
    id: "zepp-step",
    name: "刷步",
    enabled: true,
    cloud: false,
    schedule: { times: ["08:30"], weekdays: [0], jitter_mins: 0 },
    kind: "zepp-step",
    account_id: "acc-1",
    ...defaultStepSettings(),
    min_step: 0,
    max_step: 10000,
    verify: true,
    ...over,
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
  it("刷步只跑任务绑定的那个启用账号", () => {
    const enabled = [account()];
    expect(taskCanRun(zeppTask(), enabled, [])).toBe(true);
    expect(runBlockReason(zeppTask(), enabled, [])).toBeNull();
    // 有别的启用账号也不能借用：这条任务绑的是谁就只跑谁
    expect(taskCanRun(zeppTask(), [account({ id: "acc-2" })], [])).toBe(false);
    expect(taskCanRun(zeppTask({ account_id: "" }), enabled, [])).toBe(false);
    expect(runBlockReason(zeppTask({ account_id: "" }), enabled, [])).toBe("先给任务选择一个账号");
    expect(runBlockReason(zeppTask({ account_id: "gone" }), enabled, [])).toBe("绑定的账号已不存在，请重新选择账号");
    expect(taskCanRun(zeppTask(), [account({ enabled: false })], [])).toBe(false);
    expect(runBlockReason(zeppTask(), [account({ enabled: false })], [])).toBe("绑定的账号已停用，请启用或改选账号");
  });

  it("停用的账号仍算同一个账号，回执比较不用带状态后缀的展示标签", () => {
    const disabled = [account({ enabled: false })];
    expect(zeppAccountLabel(zeppTask(), disabled)).toBe("138***1111（已停用）");
    expect(zeppResultAccount(zeppTask(), disabled)).toBe("138***1111");
    expect(zeppResultAccount(zeppTask(), [account()])).toBe("138***1111");
    // 账号找不到/未绑定时无法匹配历史记录，用展示标签让旧回执显示为历史账号
    expect(zeppResultAccount(zeppTask({ account_id: "gone" }), [account()])).toBe("账号已不存在");
    expect(zeppResultAccount(zeppTask({ account_id: "" }), [account()])).toBe("未绑定账号");
  });

  it("签到看站点授权，与有没有 Zepp 账号无关", () => {
    const task = checkinTask();
    expect(taskCanRun(task, [], [conn()])).toBe(true);
    expect(taskCanRun(task, [], [])).toBe(false);
    expect(runBlockReason(task, [], [])).toBe("先绑定站点账号");
    const stale = [conn({ auth_state: "needs-auth" })];
    expect(taskCanRun(task, [], stale)).toBe(false);
    expect(runBlockReason(task, [], stale)).toBe("重新授权后才能执行");
  });

  it("已暂停的任务一律不可执行，也不必解释原因", () => {
    const accounts = [account()];
    expect(taskCanRun(zeppTask({ enabled: false }), accounts, [])).toBe(false);
    expect(runBlockReason(zeppTask({ enabled: false }), accounts, [])).toBeNull();
    const paused = checkinTask({ enabled: false });
    expect(taskCanRun(paused, accounts, [conn()])).toBe(false);
    expect(runBlockReason(paused, accounts, [])).toBeNull();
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

  it("刷步：任务要绑定存在且启用的账号，同一账号只能有一条云端刷步任务", () => {
    const accounts = [account(), account({ id: "acc-2", user: "13900002222" })];
    expect(cloudBlockReason(zeppTask(), accounts, [], [])).toBeNull();
    expect(cloudBlockReason(zeppTask({ account_id: "" }), accounts, [], [])).toBe(
      "刷步任务还没有绑定账号，请先编辑任务选择账号",
    );
    expect(cloudBlockReason(zeppTask({ account_id: "gone" }), accounts, [], [])).toBe(
      "刷步任务绑定的账号已不存在，请重新编辑任务选择账号",
    );
    const disabled = [account({ enabled: false })];
    expect(cloudBlockReason(zeppTask(), disabled, [], [])).toBe(
      "刷步任务绑定的账号 138***1111 已停用",
    );
    const otherCloud = zeppTask({ id: "zepp-step-2", cloud: true });
    expect(cloudBlockReason(zeppTask(), accounts, [zeppTask(), otherCloud], [])).toBe(
      "这个账号已经有一条由云端执行的刷步任务",
    );
    // 同一账号但那条任务不在云端：不冲突
    expect(cloudBlockReason(zeppTask(), accounts, [zeppTask(), zeppTask({ id: "zepp-step-2" })], [])).toBeNull();
    // 另一条云端任务绑的是别的账号：不冲突
    expect(cloudBlockReason(zeppTask(), accounts, [zeppTask(), zeppTask({ id: "zepp-step-2", cloud: true, account_id: "acc-2" })], [])).toBeNull();
    // 自己不算冲突
    expect(cloudBlockReason(zeppTask(), accounts, [zeppTask()], [])).toBeNull();
  });

  it("靠「退出后重新登录」签到的站点：云端没有浏览器，做不了", () => {
    const agentrouter: SiteTemplate = {
      ...relay,
      id: "agentrouter.daily-login",
      label: "AgentRouter",
      action: { Relogin: {} },
    };
    expect(cloudBlockReason(checkinTask(), [], [], [agentrouter])).toBe(
      "「AgentRouter」靠「退出后重新登录」签到，必须在浏览器里完成，暂不支持由云端执行",
    );
  });

  it("有独立签到接口并能回查状态的站点可以；状态接口是空的、或者找不到模板，都不行", () => {
    expect(cloudBlockReason(checkinTask({ template: relay.id }), [], [], [relay])).toBeNull();
    const noStatus: SiteTemplate = { ...relay, action: { Click: { status: { api: "  " } } } };
    expect(cloudBlockReason(checkinTask({ template: relay.id }), [], [], [noStatus])).toBe(
      "「Relay」没有签到状态查询接口，云端无法确认结果，暂不支持由云端执行",
    );
    expect(cloudBlockReason(checkinTask({ template: "gone" }), [], [], [relay])).toBe(
      "找不到「AgentRouter 签到」的签到模板，无法由云端执行",
    );
  });

  it("由云端执行的任务不在这台电脑上跑，「执行」按钮说明原因", () => {
    const accounts = [account()];
    const cloudZepp = zeppTask({ cloud: true });
    expect(taskCanRun(cloudZepp, accounts, [])).toBe(false);
    expect(runBlockReason(cloudZepp, accounts, [])).toBe("这个任务由云端执行，不会在这台电脑上运行");
    const cloudCheckin = checkinTask({ cloud: true });
    expect(taskCanRun(cloudCheckin, accounts, [conn()])).toBe(false);
    expect(runBlockReason(cloudCheckin, accounts, [conn()])).toBe("这个任务由云端执行，不会在这台电脑上运行");
    // 暂停的任务照旧不必解释
    expect(runBlockReason(zeppTask({ enabled: false, cloud: true }), accounts, [])).toBeNull();
  });
});
