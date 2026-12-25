import { act } from "react";
import { describe, expect, it } from "vitest";
import {
  answer,
  argsOf,
  backend,
  button,
  calls,
  click,
  cloudState,
  config,
  host,
  input,
  mocks,
  mount,
  press,
  settle,
  setupAppTest,
  toast,
  type,
  selectSoftware,
} from "./harness";
import { defaultStepSettings } from "../zeppPlan";
import { STEP_PRESETS, addSegment, removeSegment, segmentsValid, setSegmentEnd, shiftHhmm, staggerTimes, stepErrors, stepWarnings } from "../zeppPresets";

setupAppTest();

const zeppTask = () => ({
  id: "zepp-step",
  name: "刷步",
  enabled: true,
  cloud: false,
  kind: "zepp-step" as const,
  account_id: "acc-1",
  schedule: { times: ["08:30"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 },
  ...defaultStepSettings(),
});

function zeppBackend(tasks: unknown[] = []) {
  return config({
    accounts: [{ id: "acc-1", user: "13800001111", password: "pw", enabled: true }],
    tasks: tasks as never[],
  });
}

async function expandCard() {
  const btn = host.querySelector<HTMLButtonElement>(".expand-task")!;
  await act(async () => { btn.click(); });
}

function radio(_name: string, value: string): HTMLInputElement {
  const el = host.querySelector<HTMLInputElement>(`input[aria-label="目标方式"] input[value="${value}"], input[type="radio"][value="${value}"]`);
  expect(el, `找不到模式 ${value}`).not.toBeNull();
  return el!;
}

describe("刷步预设：小白一键套用", () => {
  it("任务卡里点「稳定两万」切到固定模式，保存时写进配置", async () => {
    backend.config = zeppBackend([zeppTask()]);
    await mount();
    await expandCard();
    const preset = [...host.querySelectorAll<HTMLButtonElement>(".step-preset")].find((b) => b.textContent?.includes("稳定两万"))!;
    expect(preset).toBeDefined();
    await act(async () => { preset.click(); });
    // 预设把模式改成固定，核心数字是 20000；切到固定后只露固定步数字段
    expect(radio("step", "fixed").checked).toBe(true);
    expect(input('input[aria-label="固定步数"]').value).toBe("20000");
    expect(host.textContent).not.toContain("最少步数");
    await click("保存修改");
    await settle();
    const saved = (argsOf("save_config").cfg as { tasks: Array<Record<string, unknown>> }).tasks[0];
    expect(saved.step_mode).toBe("fixed");
    expect(saved.fixed_step).toBe(20000);
  });
});

describe("四种目标方式", () => {
  it("切到每日递增后自动开启回读并提示已强制", async () => {
    backend.config = zeppBackend([zeppTask()]);
    await mount();
    await expandCard();
    const inc = radio("step", "incremental");
    await act(async () => { inc.click(); });
    expect(input('input[aria-label="每次最少追加步数"]').value).toBe("150");
    expect(input('input[aria-label="每次最多追加步数"]').value).toBe("800");
    // 回读开关在折叠分组里，打开看它是否被锁定为开启
    const head = [...host.querySelectorAll<HTMLButtonElement>(".step-group-head")].find((b) => b.textContent?.includes("校验与容错"))!;
    await act(async () => { head.click(); });
    const verify = host.querySelector<HTMLInputElement>('input[aria-label="写入后回读校验"]')!;
    expect(verify.checked).toBe(true);
    expect(verify.disabled).toBe(true);
  });

  it("切到分时段后展示示例分段，并显示跨段提示", async () => {
    backend.config = zeppBackend([zeppTask()]);
    await mount();
    await expandCard();
    const seg = radio("step", "segments");
    await act(async () => { seg.click(); });
    expect(host.querySelectorAll(".step-seg-row")).toHaveLength(3);
    expect(host.textContent).toContain("最少=最多就是固定值");
  });

  it("切到区间随机后回到最少/最多步数字段", async () => {
    backend.config = zeppBackend([zeppTask()]);
    await mount();
    await expandCard();
    await act(async () => { radio("step", "fixed").click(); });
    await act(async () => { radio("step", "range").click(); });
    expect(input('input[aria-label="最少步数"]').value).toBe("18000");
    expect(input('input[aria-label="最多步数"]').value).toBe("25000");
  });
});

describe("带步数设置新建刷步任务", () => {
  it("用预设在新建弹窗里一次带参，多个账号都拿到同样的设置", async () => {
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
      ],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const picks = [...host.querySelectorAll<HTMLInputElement>(".account-pick input")];
    for (const p of picks) await act(async () => { p.click(); });
    const preset = host.querySelector<HTMLSelectElement>('.create-zepp select[aria-label="步数预设"]')!;
    await act(async () => {
      preset.value = "commute";
      preset.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
    expect(calls("add_zepp_tasks")).toHaveLength(0);
    await click("创建 2 条任务");
    await settle();
    const plan = argsOf("add_zepp_tasks").plan as { zepp: Record<string, unknown> };
    expect(plan.zepp).toMatchObject({ step_mode: "range", min_step: 8000, max_step: 12000, ramp_floor_pct: 60 });
    expect(backend.config.tasks).toHaveLength(2);
    expect((backend.config.tasks[0] as unknown as Record<string, unknown>).min_step).toBe(8000);
    expect((backend.config.tasks[1] as unknown as Record<string, unknown>).max_step).toBe(12000);
  });

  it("多账号错峰：第二个账号的时间表顺延 stagger 分钟，配额提示按总次数算", async () => {
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
      ],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    for (const p of [...host.querySelectorAll<HTMLInputElement>(".account-pick input")]) {
      await act(async () => { p.click(); });
    }
    // 选中第二个账号后直接展示错峰和各自的时点
    const stagger = input('input[aria-label="多账号错峰分钟数"]');
    await type(stagger, "15");
    await settle();
    expect(host.querySelector(".create-quota")?.textContent).toContain("2 条任务");
    expect(host.querySelector(".create-quota")?.textContent).toContain("每天共 6 次");
    await click("批量编辑");
    await type(input(".create-time textarea"), "08:30 23:55");
    expect(host.querySelector(".create-quota")?.textContent).toContain("每天共 3 次");
    expect(host.querySelector(".create-preview")?.textContent).toContain("08:45");
    expect(host.querySelector(".create-preview")?.textContent).toContain("跨午夜的时点会跳过");
    await type(input(".create-time textarea"), "23:55");
    expect(button("创建 2 条任务")?.disabled).toBe(false);
    expect(host.querySelector(".create-quota")?.textContent).toContain("每天共 2 次");
    expect([...host.querySelectorAll(".create-preview .ed-details > div b")]
      .map((row) => row.textContent)).toEqual(["23:55", "23:55"]);
    expect(host.querySelector(".create-preview")?.textContent).toContain("沿用原时间表");
    await type(input(".create-time textarea"), "08:30 12:39 22:49");
    await click("创建 2 条任务");
    await settle();
    const plan = argsOf("add_zepp_tasks").plan as { zepp: Record<string, unknown> };
    expect(plan.zepp.stagger_mins).toBe(15);
    const times = (backend.config.tasks as Array<{ schedule: { times: string[] } }>).map((t) => t.schedule.times);
    expect(times[0]).toEqual(["08:30", "12:39", "22:49"]);
    // 第二个账号整体 +15 分钟；22:49 不跨日逻辑由后端负责，这里仅断言传给后端的 stagger 值
    expect(plan.zepp).toMatchObject({ stagger_mins: 15 });
  });

  it("批量创建门控：免费/Starter 档一次只能选一个账号，并提示升级", async () => {
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
      ],
      tasks: [],
    });
    backend.cloud = cloudState({ paired: true, logged_in: true, account_email: "lin@example.com", device_id: 1 });
    backend.cloudDashboard = {
      email: "lin@example.com", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: {
        tier: "free", name: "Free", subtitle: "免费版", status: "free", current_period_end: null,
        membership_enabled: true, alipay_qr: null,
        entitlements: { cloud_tasks: 1, cloud_accounts: 3, devices: 1, daily_cloud_runs: 30, log_retention_days: 7, webhook: false, batch_create: false, ai_daily_limit: 30 },
        usage: { cloud_tasks: 0, cloud_accounts: 0, devices: 1, daily_cloud_runs: { used: 0, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 } },
      },
    };
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const picks = [...host.querySelectorAll<HTMLInputElement>(".account-pick input")];
    await act(async () => { picks[0].click(); });
    expect(picks[1].type).toBe("radio");
    expect(host.querySelector(".create-batch-gate")?.textContent).toContain("多账号批量创建与错峰需要 Plus 或更高档位");
    // 换选账号：仍是单选，不会累加
    expect(picks[1].disabled).toBe(false);
    await act(async () => { picks[1].click(); });
    expect(host.querySelectorAll(".account-pick input:checked")).toHaveLength(1);
    expect(button("创建任务")?.disabled).toBe(false);
    expect(button("创建 2 条任务")).toBeUndefined();
    expect(host.querySelector('input[aria-label="多账号错峰分钟数"]')).toBeNull();
  });

  it("批量创建门控：提示里的「升级会员」就地弹出会员中心，不丢新建任务草稿", async () => {
    const freeMembership = {
      tier: "free", name: "Free", subtitle: "免费版", status: "free", current_period_end: null,
      membership_enabled: true, alipay_qr: null,
      entitlements: { cloud_tasks: 1, cloud_accounts: 3, devices: 1, daily_cloud_runs: 30, log_retention_days: 7, webhook: false, batch_create: false, ai_daily_limit: 30 },
      usage: { cloud_tasks: 0, cloud_accounts: 0, devices: 1, daily_cloud_runs: { used: 0, limit: 30, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 } },
    };
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
      ],
      tasks: [],
    });
    backend.cloud = cloudState({ paired: true, logged_in: true, account_email: "lin@example.com", device_id: 1 });
    backend.cloudDashboard = {
      email: "lin@example.com", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: freeMembership,
    };
    backend.membershipStatus = freeMembership;
    // 需要可选的套餐才能走到升级页，空列表只会显示暂无套餐。
    backend.membershipPlans = [{
      tier: "plus", name: "Plus", subtitle: "个人版", monthly_price_cents: 1990,
      max_tasks: 15, max_accounts: 30, max_devices: 4, daily_runs: 300, log_retention_days: 30,
      webhook: true, batch_create: true, ai_daily_limit: 200, sort_order: 2,
      periods: [{ months: 1, price_cents: 1990, first_price_cents: null }],
    }];
    backend.membershipOrders = [];
    backend.membershipNotices = { notices: [], unread: 0 };
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const create = host.querySelector<HTMLElement>('[role="dialog"][aria-labelledby="task-create-title"]')!;
    const gate = create.querySelector<HTMLElement>(".create-batch-gate")!;
    expect(gate.textContent).not.toContain("可到「云端中心 → 会员」升级");
    await press(create.querySelector(".create-advanced"), "更多设置");
    await type(input(".create-name input"), "待创建任务");
    await click("返回任务");
    const upgradeButton = [...gate.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "升级会员")!;
    expect(upgradeButton).toBeDefined();
    // 守卫验证：去掉 TaskCreateModal 里 useModalFocus 的 !upgrading 暂停（改回只判 !confirmLeave），
    // 本用例在「Esc 后不弹未保存确认」处变红；把提示改回没有按钮的纯文字则在 upgradeButton 处变红。
    await act(async () => { upgradeButton.click(); });
    await settle();
    // 就地弹会员中心，不切到云端页；新建任务弹窗留在下面，草稿没丢
    expect(host.querySelector("#view-cloud")!.hasAttribute("hidden")).toBe(true);
    const membership = host.querySelector<HTMLElement>('dialog[aria-label="会员中心"]')!;
    expect(membership).not.toBeNull();
    expect(membership.textContent).toContain("选择套餐");
    expect(create.isConnected).toBe(true);
    // Esc 只关最上层会员弹框：下面的新建任务弹窗不该被一起关掉，也不该弹未保存确认
    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await settle();
    expect(host.querySelector(".task-unsaved-dialog")).toBeNull();
    expect(host.querySelector('[role="dialog"][aria-labelledby="task-create-title"]')).not.toBeNull();
    // 关闭会员弹框回到新建任务弹窗
    const closeButton = membership.querySelector<HTMLButtonElement>('button[aria-label="关闭会员中心"]')!;
    expect(closeButton).not.toBeNull();
    await act(async () => { closeButton.click(); });
    await settle();
    expect(host.querySelector('dialog[aria-label="会员中心"]')).toBeNull();
    expect(host.querySelector('[role="dialog"][aria-labelledby="task-create-title"]')).not.toBeNull();
    await click("更多设置");
    expect(input(".create-name input").value).toBe("待创建任务");
  });

  it("批量创建门控：Plus 档可以多选并显示错峰设置", async () => {
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
      ],
      tasks: [],
    });
    backend.cloud = cloudState({ paired: true, logged_in: true, account_email: "lin@example.com", device_id: 1 });
    backend.cloudDashboard = {
      email: "lin@example.com", is_admin: false, admin_api: true, tasks: [], devices: [], runs: [], jobs: [],
      membership: {
        tier: "plus", name: "Plus", subtitle: "个人版", status: "active", current_period_end: 1_800_000_000,
        membership_enabled: true, alipay_qr: null,
        entitlements: { cloud_tasks: 15, cloud_accounts: 20, devices: 3, daily_cloud_runs: 200, log_retention_days: 30, webhook: true, batch_create: true, ai_daily_limit: 200 },
        usage: { cloud_tasks: 0, cloud_accounts: 0, devices: 1, daily_cloud_runs: { used: 0, limit: 200, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 } },
      },
    };
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const picks = [...host.querySelectorAll<HTMLInputElement>(".account-pick input")];
    await act(async () => { picks[0].click(); });
    expect(picks[1].disabled).toBe(false);
    expect(host.querySelector(".create-batch-gate")).toBeNull();
    await act(async () => { picks[1].click(); });
    expect(host.querySelectorAll(".account-pick input:checked")).toHaveLength(2);
    expect(button("创建 2 条任务")?.disabled).toBe(false);
  });

  it("步数设置有误时禁用创建并说明原因", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001111", password: "pw", enabled: true }],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    await click("自定义");
    await act(async () => { radio("step", "fixed").click(); });
    const fixed = input('input[aria-label="固定步数"]');
    await type(fixed, "200000");
    await settle();
    await click("返回任务");
    const submit = host.querySelector<HTMLButtonElement>('.create-form button[type="submit"]')!;
    expect(submit.disabled).toBe(true);
    expect(host.querySelector(".create-block-reason")?.textContent).toContain("固定步数需在 1–100000 之间");
  });
});

describe("最小间隔的二次确认", () => {
  it("手动执行被拦住时弹确认框，点「仍要执行」带 force=true 重发", async () => {
    backend.config = zeppBackend([{ ...zeppTask(), enabled: true, min_gap_mins: 60 }]);
    // 后端预检返回拦截原因
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "zepp_min_gap_block") return "距上次成功写入仅 10 分钟（最小间隔 60 分钟），本次跳过";
      return answer(name, args ?? {});
    });
    await mount();
    await click("执行");
    await settle();
    expect(host.querySelector(".task-gap-dialog")?.textContent).toContain("距上次成功写入不足最小间隔");
    expect(calls("run_task")).toHaveLength(0);
    await click("仍要执行");
    await settle();
    expect(argsOf("run_task")).toEqual({ taskId: "zepp-step", force: true });
    expect(toast()).toBeDefined();
  });

  it("没有最小间隔拦截时直接执行，不弹确认框", async () => {
    backend.config = zeppBackend([zeppTask()]);
    await mount();
    await click("执行");
    await settle();
    expect(host.querySelector(".task-gap-dialog")).toBeNull();
    expect(argsOf("run_task")).toEqual({ taskId: "zepp-step" });
  });
});

describe("zeppPresets 纯函数", () => {
  it("预设的 patch 都合法，且匹配自身", () => {
    for (const p of STEP_PRESETS) {
      const s = { ...defaultStepSettings(), ...p.patch };
      expect(stepErrors(s), p.id).toEqual([]);
    }
  });

  it("分段切割与合并保持首尾相接", () => {
    const segs = STEP_PRESETS.find((p) => p.id === "segments")!.patch.segments!;
    const cut = addSegment(segs);
    expect(cut).toHaveLength(4);
    expect(segmentsValid(cut)).toBe(true);
    const merged = removeSegment(cut, 1);
    expect(merged).toHaveLength(3);
    expect(segmentsValid(merged)).toBe(true);
    const end = setSegmentEnd(segs, 0, "10:00")!;
    expect([end[0].to, end[1].from]).toEqual(["10:00", "10:00"]);
    expect(segmentsValid(end)).toBe(true);
    expect(setSegmentEnd(segs, 0, "20:00")).toBeNull();
    expect(setSegmentEnd(segs, segs.length - 1, "23:00")).toBeNull();
  });

  it("单日上限低于目标时给出截断提醒", () => {
    const w = stepWarnings({ ...defaultStepSettings(), step_mode: "fixed", fixed_step: 20000, daily_cap: 15000 });
    expect(w.join("")).toContain("低于目标");
  });

  it("错峰时间平移与越界丢弃", () => {
    expect(shiftHhmm("08:30", 15)).toBe("08:45");
    expect(shiftHhmm("23:50", 15)).toBeNull();
    expect(staggerTimes(["08:30", "22:49"], 1, 15)).toEqual(["08:45", "23:04"]);
    expect(staggerTimes(["23:50"], 1, 15)).toEqual(["23:50"]);
    expect(staggerTimes(["08:30"], 0, 15)).toEqual(["08:30"]);
  });
});
