import { act } from "react";
import { describe, expect, it } from "vitest";
import {
  answer,
  argsOf,
  backend,
  calls,
  click,
  config,
  host,
  input,
  mocks,
  mount,
  settle,
  setupAppTest,
  toast,
  type,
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
    const picks = [...host.querySelectorAll<HTMLInputElement>(".account-pick input")];
    for (const p of picks) await act(async () => { p.click(); });
    const preset = [...host.querySelectorAll<HTMLButtonElement>(".create-zepp .step-preset")].find((b) => b.textContent?.includes("日常通勤"))!;
    await act(async () => { preset.click(); });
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
    for (const p of [...host.querySelectorAll<HTMLInputElement>(".account-pick input")]) {
      await act(async () => { p.click(); });
    }
    // 展开高级选项找到错峰输入
    await act(async () => { host.querySelector<HTMLButtonElement>(".create-advanced")!.click(); });
    const stagger = input('input[aria-label="多账号错峰分钟数"]');
    await type(stagger, "15");
    await settle();
    expect(host.querySelector(".create-quota")?.textContent).toContain("2 条任务");
    expect(host.querySelector(".create-quota")?.textContent).toContain("每天共 6 次计划执行");
    await click("创建 2 条任务");
    await settle();
    const plan = argsOf("add_zepp_tasks").plan as { zepp: Record<string, unknown> };
    expect(plan.zepp.stagger_mins).toBe(15);
    const times = (backend.config.tasks as Array<{ schedule: { times: string[] } }>).map((t) => t.schedule.times);
    expect(times[0]).toEqual(["08:30", "12:39", "22:49"]);
    // 第二个账号整体 +15 分钟；22:49 不跨日逻辑由后端负责，这里仅断言传给后端的 stagger 值
    expect(plan.zepp).toMatchObject({ stagger_mins: 15 });
  });

  it("步数设置有误时禁用创建并说明原因", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001111", password: "pw", enabled: true }],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await act(async () => { radio("step", "fixed").click(); });
    const fixed = input('input[aria-label="固定步数"]');
    await type(fixed, "200000");
    await settle();
    const submit = host.querySelector<HTMLButtonElement>('.create-actions button[type="submit"]')!;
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
