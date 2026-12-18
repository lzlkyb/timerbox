import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Account, RunRecord, SiteCheckinTask, SiteConnection, SiteTemplate, TaskConfig, ZeppStepTask } from "./api";
import TaskCard from "./TaskCard";
import { AUTO_DISARM_MS } from "./useTwoStep";
import { defaultStepSettings } from "./zeppPlan";

const tpl: SiteTemplate = {
  id: "agentrouter.daily-login",
  version: 1,
  label: "AgentRouter",
  origin: "https://agentrouter.org",
  action: { Relogin: {} },
  methods: [{ id: "github", label: "GitHub", verified: false }],
};

function checkinTask(over: Partial<SiteCheckinTask> = {}): SiteCheckinTask {
  return {
    id: "site-checkin",
    name: "AgentRouter 签到",
    enabled: true,
    cloud: false,
    schedule: { times: ["09:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 },
    kind: "site-checkin",
    template: tpl.id,
    connection: "c1",
    ...over,
  };
}

const zeppTask: ZeppStepTask = {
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
  auto_bind: true,
};

function account(over: Partial<Account> = {}): Account {
  return { id: "acc-1", user: "13800001111", password: "pw", enabled: true, ...over };
}

/** New API 一族的站点：有独立的签到接口，能回查状态 —— 云端靠接口就能签到 */
const relay: SiteTemplate = {
  id: "custom:relay.example",
  version: 1,
  label: "Relay",
  origin: "https://relay.example",
  action: { Click: { status: { api: "/api/user/self" } } },
  methods: [{ id: "github", label: "GitHub", verified: false }],
};

function conn(over: Partial<SiteConnection> = {}): SiteConnection {
  return {
    id: "c1",
    template: tpl.id,
    login_method: "github",
    account_label: "ab***wxyz",
    auth_state: "ok",
    verification: { first_day: "2026-12-12", verified_day: "2026-12-13" },
    paused_tasks: [],
    ...over,
  };
}

let host: HTMLDivElement;
let root: Root;
const onBind = vi.fn();
const onUnbind = vi.fn();
const onNotify = vi.fn();
const onSetCloud = vi.fn();

async function mount(
  task: TaskConfig,
  connections: SiteConnection[] = [],
  binding = false,
  over: {
    accounts?: Account[];
    tasks?: TaskConfig[];
    templates?: SiteTemplate[];
    handingOff?: boolean;
    record?: RunRecord;
    onSetCloud?: (task: TaskConfig, enabled: boolean) => Promise<void>;
    onChange?: (patch: unknown) => void;
    onCommit?: (taskDraft?: TaskConfig) => Promise<boolean>;
  } = {},
) {
  await act(async () => {
    root.render(
      <TaskCard
        task={task}
        record={over.record}
        connections={connections}
        templates={over.templates ?? [tpl]}
        binding={binding}
        running={false}
        accounts={over.accounts ?? [account()]}
        tasks={over.tasks ?? [task]}
        onChange={over.onChange ?? vi.fn()}
        onCommit={over.onCommit ?? vi.fn(async () => true)}
        onChangeSchedule={vi.fn()}
        onRun={vi.fn()}
        onRemove={vi.fn()}
        onBind={onBind}
        onUnbind={onUnbind}
        handingOff={over.handingOff}
        onSetCloud={over.onSetCloud}
        onNotify={onNotify}
      />,
    );
  });
}

function button(text: string): HTMLButtonElement | undefined {
  return [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
}

async function click(text: string) {
  const target = button(text);
  expect(target, `找不到按钮：${text}`).toBeDefined();
  await act(async () => { target!.click(); });
}

/** 展开设置是纯图标按钮，没有文字 */
async function expand() {
  const target = host.querySelector<HTMLButtonElement>(".expand-task");
  expect(target, "找不到展开设置的按钮").not.toBeNull();
  await act(async () => { target!.click(); });
}

/** 展开刷步设置里的某个折叠分组（如「设备与自动绑定」） */
async function openGroup(title: string) {
  const head = [...host.querySelectorAll<HTMLButtonElement>(".step-group-head")]
    .find((b) => b.textContent?.includes(title));
  expect(head, `找不到折叠分组：${title}`).toBeDefined();
  await act(async () => { head!.click(); });
}

/** 标签行里的文字：类型、站点授权状态 */
function tags(): (string | undefined)[] {
  return [...host.querySelectorAll(".task-tags > span")].map((e) => e.textContent?.trim());
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  HTMLDialogElement.prototype.showModal = function () { this.setAttribute("open", ""); };
  HTMLDialogElement.prototype.close = function () { this.removeAttribute("open"); };
  onBind.mockReset();
  onUnbind.mockReset();
  onNotify.mockReset();
  onSetCloud.mockReset();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => { root.unmount(); });
  host.remove();
});

describe("签到任务卡的授权状态", () => {
  it("授权可用：显示站点与脱敏账号，可以执行", async () => {
    await mount(checkinTask(), [conn()]);
    expect(tags()).toEqual(["本地", "ab***wxyz"]);
    await expand();
    expect(host.textContent).toContain("AgentRouter · 本机已验证");
    expect(button("执行")).toBeDefined();
    expect(button("执行")?.disabled).toBe(false);
    expect(button("绑定账号")).toBeUndefined();
    expect(button("重新授权")).toBeUndefined();
  });

  it("没有授权记录：标「待授权」，执行的位置换成绑定账号", async () => {
    await mount(checkinTask(), []);
    expect(host.querySelector(".task-result")?.textContent).toContain("待授权");
    expect(button("执行")).toBeUndefined();
    await click("绑定账号");
    expect(onBind).toHaveBeenCalledWith(checkinTask(), "bind");
  });

  it("授权失效：标「需重新授权」，引导去重新登录而不是执行", async () => {
    await mount(checkinTask(), [conn({ auth_state: "needs-auth" })]);
    expect(host.querySelector(".task-result")?.textContent).toContain("需重新授权");
    expect(button("执行")).toBeUndefined();
    await click("重新授权");
    expect(onBind).toHaveBeenCalledWith(checkinTask(), "reauth");
  });

  it("授权状态恢复了、但任务还在暂停清单里：仍然算需要重新授权", async () => {
    await mount(checkinTask({ enabled: false }), [conn({ paused_tasks: ["site-checkin"] })]);
    expect(host.querySelector(".task-result")?.textContent).toContain("需重新授权");
  });

  it("已有绑定在进行：绑定按钮先停下", async () => {
    await mount(checkinTask(), [], true);
    expect(button("绑定账号")?.disabled).toBe(true);
  });

  it("没有可用的授权时，即使任务已暂停也给出绑定入口", async () => {
    await mount(checkinTask({ enabled: false }), []);
    expect(host.querySelector(".task-meta")?.textContent).toContain("已暂停");
    expect(button("绑定账号")).toBeDefined();
  });
});

describe("解除授权要两段确认", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  /** 进入待确认之后，第二下要隔这么久才算有意的确认 */
  async function passHold() {
    await act(async () => { vi.advanceTimersByTime(700); });
  }

  it("第一次只是提醒，第二次才真的解除", async () => {
    await mount(checkinTask(), [conn()]);
    await expand();
    await click("解除授权");
    expect(onUnbind).not.toHaveBeenCalled();
    expect(onNotify).toHaveBeenCalled();

    await passHold();
    await click("确认解除授权");
    expect(onUnbind).toHaveBeenCalledWith(checkinTask());
  });

  it("连点两下不算确认：按钮换了样子，位置没变，第二下正好落在「确认解除授权」上", async () => {
    await mount(checkinTask(), [conn()]);
    await expand();
    await click("解除授权");
    await click("确认解除授权");
    expect(onUnbind).not.toHaveBeenCalled();
    // 还停在待确认：隔一会儿再点才是有意的
    expect(button("确认解除授权")).toBeDefined();
    await passHold();
    await click("确认解除授权");
    expect(onUnbind).toHaveBeenCalledTimes(1);
  });

  it("一直不点第二下，就自己退出待确认", async () => {
    await mount(checkinTask(), [conn()]);
    await expand();
    await click("解除授权");
    await act(async () => { vi.advanceTimersByTime(AUTO_DISARM_MS + 1); });
    expect(button("确认解除授权")).toBeUndefined();
    expect(button("解除授权")).toBeDefined();
  });
});

describe("刷步任务卡", () => {
  it("绑定了启用的账号：显示脱敏账号，可以执行", async () => {
    await mount(zeppTask, [conn()]);
    expect(tags()).toEqual(["138***1111"]);
    expect(button("执行")?.disabled).toBe(false);
    expect(button("执行")?.title).toBe("立即执行这个任务");
    // 展开后没有站点账号这一栏
    await expand();
    expect(host.textContent).not.toContain("站点账号");
  });

  it("没有绑定账号时不能执行，并说明原因", async () => {
    await mount({ ...zeppTask, account_id: "" }, [conn()]);
    expect(tags()).toEqual(["未绑定账号"]);
    expect(button("执行")?.disabled).toBe(true);
    expect(button("执行")?.title).toBe("先给任务选择一个账号");
    await expand();
    expect(button("执行")?.title).toBe("先给任务选择一个账号");
    expect(host.querySelector<HTMLSelectElement>('select[aria-label="执行账号"]')?.value).toBe("");
  });

  it("绑定的账号已停用：不能执行，并在编辑抽屉里改选", async () => {
    await mount(zeppTask, [conn()], false, { accounts: [account({ enabled: false })] });
    expect(tags()).toEqual(["138***1111（已停用）"]);
    expect(button("执行")?.disabled).toBe(true);
    expect(button("执行")?.title).toBe("绑定的账号已停用，请启用或改选账号");
  });

  it("编辑抽屉里可以改选执行账号", async () => {
    const onChange = vi.fn();
    const onCommit = vi.fn(async () => true);
    const second = account({ id: "acc-2", user: "13900002222" });
    await mount(zeppTask, [], false, { accounts: [account(), second], onChange, onCommit });
    await expand();
    const select = host.querySelector<HTMLSelectElement>('select[aria-label="执行账号"]')!;
    expect(select.value).toBe("acc-1");
    await act(async () => {
      select.value = "acc-2";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(onChange).not.toHaveBeenCalled();
    expect(onCommit).not.toHaveBeenCalled();
    expect(button("保存修改")?.disabled).toBe(false);
    await click("保存修改");
    expect(onCommit).toHaveBeenCalledWith(expect.objectContaining({ account_id: "acc-2" }));
  });

  it("新账号首次刷步会自动绑定测试设备，可在编辑里关掉", async () => {
    const onChange = vi.fn();
    const onCommit = vi.fn(async () => true);
    await mount(zeppTask, [], false, { onChange, onCommit });
    await expand();
    await openGroup("设备与自动绑定");
    const toggle = host.querySelector<HTMLInputElement>('input[aria-label="自动绑定测试设备"]');
    expect(toggle, "编辑抽屉里应有自动绑定测试设备的开关").not.toBeNull();
    expect(toggle!.checked).toBe(true);
    expect(host.textContent).toContain("否则微信运动不会同步");
    await act(async () => { toggle!.click(); });
    expect(host.querySelector<HTMLInputElement>('input[aria-label="自动绑定测试设备"]')!.checked).toBe(false);
    await click("保存修改");
    expect(onCommit).toHaveBeenCalledWith(expect.objectContaining({ auto_bind: false }));
  });

  it("关闭自动绑定后卡片上仍显示为关闭", async () => {
    await mount({ ...zeppTask, auto_bind: false });
    await expand();
    await openGroup("设备与自动绑定");
    const toggle = host.querySelector<HTMLInputElement>('input[aria-label="自动绑定测试设备"]')!;
    expect(toggle.checked).toBe(false);
    expect(host.querySelector(".muted")?.textContent).toBeDefined();
    expect(host.textContent).toContain("已关闭");
  });

  it("云端任务不能直接换绑账号", async () => {
    const second = account({ id: "acc-2", user: "13900002222" });
    await mount({ ...zeppTask, cloud: true }, [], false, { accounts: [account(), second] });
    await expand();
    const select = host.querySelector<HTMLSelectElement>('select[aria-label="执行账号"]')!;
    expect(select.disabled).toBe(true);
    expect(host.textContent).toContain("由云端执行的任务不能直接换绑账号，请先切回本机再改。");
  });

  it("首次自动绑定后回执显示设备已绑定，并提示检查微信授权", async () => {
    const record: RunRecord = {
      id: "r1", time: "2026-12-17 08:30:00", trigger: "定时", task_id: zeppTask.id, task_name: zeppTask.name,
      success: 1, failed: 0,
      results: [{
        user: "138***1111", success: true, step: 18690, cloud_step: 18690, device: "小米手环 2",
        message: "写入 18690 步 [success] · 回读校验通过 · 已自动绑定测试设备", elapsed_ms: 10, from_cache: true,
      }],
    };
    await mount(zeppTask, [], false, { record });
    await expand();
    const line = host.querySelector(".zepp-device-line");
    expect(line?.textContent).toContain("设备：小米手环 2");
    expect(line?.textContent).toContain("已绑定");
    expect(line?.textContent).toContain("本次自动绑定");
    expect(host.querySelector(".zepp-aftercare")?.textContent).toContain("我的 → 第三方接入");
  });

  it("关闭自动绑定且账号无设备时，回执明确标出设备未绑定", async () => {
    const record: RunRecord = {
      id: "r2", time: "2026-12-17 08:30:00", trigger: "定时", task_id: zeppTask.id, task_name: zeppTask.name,
      success: 0, failed: 1,
      results: [{
        user: "138***1111", success: false, step: null, cloud_step: null, device: "",
        message: "账号未绑定任何设备，且已关闭自动绑定测试设备", elapsed_ms: 10, from_cache: false,
      }],
    };
    await mount({ ...zeppTask, auto_bind: false }, [], false, { record });
    await expand();
    const line = host.querySelector(".zepp-device-line.unbound");
    expect(line?.textContent).toContain("设备：未绑定");
    expect(line?.textContent).toContain("微信运动不会同步");
  });
});

describe("由云端执行", () => {
  /** 「执行位置」里的开关。展开设置之后才有 */
  it("交接回执到达前显示等待同步并锁住位置", async () => {
    await mount({ ...zeppTask, cloud: true }, [], false, { handingOff: true, onSetCloud: vi.fn() });
    expect(host.textContent).toContain("等待同步");
    expect(host.querySelectorAll(".task-location button:disabled")).toHaveLength(1);
  });

  function cloudSwitch(): HTMLInputElement | null {
    return host.querySelector<HTMLInputElement>('input[aria-label="由云端执行"]');
  }

  function alerts(): string[] {
    return [...host.querySelectorAll('[role="alert"]')].map((e) => e.textContent?.trim() ?? "");
  }

  async function flip() {
    const target = cloudSwitch();
    expect(target, "找不到「由云端执行」的开关").not.toBeNull();
    await act(async () => { target!.click(); });
  }

  it("刷步：绑定了启用账号才有开关；打开时把新状态交给上层", async () => {
    await mount(zeppTask, [], false, { onSetCloud });
    await expand();
    expect(cloudSwitch()?.checked).toBe(false);
    expect(host.textContent).toContain("这台电脑");
    // 开之前先讲清楚这意味着什么
    expect(host.textContent).toContain(
      "电脑关机时由云端按计划代为执行；开启会把该站点的登录会话加密上传到你的云端服务器（Zepp 则是账号密码），可随时关闭并删除。",
    );

    await flip();
    expect(onSetCloud).toHaveBeenCalledWith(zeppTask, true);
    // 上层还没把新配置传回来之前，开关不抢着显示打开的状态
    expect(cloudSwitch()?.checked).toBe(false);
    expect(alerts()).toEqual([]);
  });

  it("刷步没有绑定账号：不出开关，只说明原因", async () => {
    const task: TaskConfig = { ...zeppTask, account_id: "" };
    await mount(task, [], false, { onSetCloud });
    await expand();
    expect(cloudSwitch()).toBeNull();
    expect(host.textContent).toContain("刷步任务还没有绑定账号，请先编辑任务选择账号");
  });

  it("绑定的账号已停用：不出开关，说明原因", async () => {
    await mount(zeppTask, [], false, { onSetCloud, accounts: [account({ enabled: false })] });
    await expand();
    expect(cloudSwitch()).toBeNull();
    expect(host.textContent).toContain("刷步任务绑定的账号 138***1111 已停用");
  });

  it("其他重新登录站点仍说明云端限制", async () => {
    const template = "other.daily-login";
    await mount(checkinTask({ template }), [conn({ template })], false, { templates: [{ ...tpl, id: template }] });
    await expand();
    expect(cloudSwitch()).toBeNull();
    expect(host.textContent).toContain("必须在浏览器里完成，暂不支持由云端执行");
  });

  it.each(["browser", "agentrouter", "agentrouter-claim"] as const)("AgentRouter 本地任务 %s 隐藏两处上云入口", async (site) => {
    const task: TaskConfig = site === "browser" ? checkinTask() : { ...checkinTask(), kind: "daily-checkin", site };
    await mount(task, [conn()], false, { onSetCloud });
    expect(host.querySelector(".task-location button")).toBeNull();
    expect(host.querySelector(".task-tags")?.textContent).toContain("本地");
    await expand();
    expect(cloudSwitch()).toBeNull();
    expect(host.textContent).not.toContain("云端");
  });

  it("已在云端的 AgentRouter 任务仍能切回本地", async () => {
    const task: TaskConfig = { ...checkinTask(), kind: "daily-checkin", site: "agentrouter-claim", cloud: true };
    await mount(task, [], false, { onSetCloud });
    await expand();
    await flip();
    await click("确认切回本地");
    expect(onSetCloud).toHaveBeenCalledWith(task, false);
  });

  it("有独立签到接口的站点可以由云端执行", async () => {
    const task = checkinTask({ template: relay.id });
    await mount(task, [conn({ template: relay.id })], false, {
      templates: [relay],
      onSetCloud,
    });
    await expand();
    expect(cloudSwitch()).not.toBeNull();
    expect(host.textContent).toContain("登录会话加密上传到你的云端服务器");

    await flip();
    expect(onSetCloud).toHaveBeenCalledWith(task, true);
  });

  it("处理中：开关先停住，旁边说明在等什么；结束后恢复", async () => {
    let finish!: () => void;
    onSetCloud.mockImplementation(() => new Promise<void>((resolve) => { finish = resolve; }));
    await mount(zeppTask, [], false, { onSetCloud });
    await expand();

    await flip();
    expect(cloudSwitch()?.disabled).toBe(true);
    expect(host.textContent).toContain("正在上传账号信息…");
    expect(host.querySelector(".toggle-row .spinner")).not.toBeNull();

    await act(async () => { finish(); });
    expect(cloudSwitch()?.disabled).toBe(false);
    expect(host.textContent).not.toContain("正在上传");
    expect(host.querySelector(".toggle-row .spinner")).toBeNull();
  });

  it("站点签到的等待说明是「读取登录会话」：这一步要开一次浏览器", async () => {
    let finish!: () => void;
    onSetCloud.mockImplementation(() => new Promise<void>((resolve) => { finish = resolve; }));
    await mount(checkinTask({ template: relay.id }), [conn({ template: relay.id })], false, {
      templates: [relay],
      onSetCloud,
    });
    await expand();
    await flip();
    expect(host.textContent).toContain("正在读取站点登录会话并上传…");
    await act(async () => { finish(); });
  });

  it("后端拒绝：原因留在卡片上，开关不动", async () => {
    onSetCloud.mockRejectedValue("开启云端执行失败：登录已失效，请先重新连接站点账号");
    await mount(checkinTask({ template: relay.id }), [conn()], false, {
      templates: [relay],
      onSetCloud,
    });
    await expand();

    await flip();
    expect(alerts()).toEqual(["开启云端执行失败：登录已失效，请先重新连接站点账号"]);
    expect(cloudSwitch()?.checked).toBe(false);
    expect(cloudSwitch()?.disabled).toBe(false);
  });

  it("已经由云端执行：标出来，并允许从任务卡直接触发", async () => {
    const task: TaskConfig = { ...zeppTask, cloud: true };
    await mount(task, [], false, { onSetCloud });
    expect(host.querySelector('.task-location [aria-pressed="true"]')?.textContent).toBe("云端");
    expect(button("执行")?.disabled).toBe(false);
    expect(button("执行")?.title).toBe("立即执行这个任务");

    await expand();
    expect(cloudSwitch()?.checked).toBe(true);
    expect(host.textContent).toContain("云端执行");
    await flip();
    expect(onSetCloud).not.toHaveBeenCalled();
    await click("确认切回本地");
    expect(onSetCloud).toHaveBeenCalledWith(task, false);
  });

  it("已经开着、可条件已经不满足：说出来，别让它悄悄不跑", async () => {
    const other: TaskConfig = { ...zeppTask, id: "zepp-step-2", cloud: true };
    await mount({ ...zeppTask, cloud: true }, [], false, { tasks: [{ ...zeppTask, cloud: true }, other] });
    await expand();
    expect(alerts()).toEqual([
      "云端执行的条件已不满足：这个账号已经有一条由云端执行的刷步任务",
    ]);
  });
});

describe("站点官方标识", () => {
  it("日常签到任务按站点显示官方标识，而不是统一的钥匙图标", async () => {
    const workbuddy: TaskConfig = { ...checkinTask({ template: "custom:relay.example" }), kind: "daily-checkin", site: "workbuddy" };
    await mount(workbuddy, [], false, { templates: [] });
    const logo = host.querySelector<HTMLImageElement>(".task-identity .site-logo img");
    expect(logo, "WorkBuddy 任务应显示官方标识").not.toBeNull();
    expect(logo!.getAttribute("src")).toMatch(/^data:image\/svg\+xml/);
    expect(host.querySelector(".task-identity .tile-site-checkin")).toBeNull();
  });

  it("AgentRouter 与简直了共用官方图，但主色环不同，列表中能区分", async () => {
    const ar: TaskConfig = { ...checkinTask({ template: "custom:relay.example" }), kind: "daily-checkin", site: "agentrouter" };
    await mount(ar, [], false, { templates: [] });
    const arLogo = host.querySelector<HTMLElement>(".task-identity .site-logo")!;
    const arSrc = arLogo.querySelector("img")!.getAttribute("src")!;
    const arRing = arLogo.style.getPropertyValue("--site-logo-ring");

    const jzl: TaskConfig = { ...checkinTask({ template: "custom:relay.example" }), kind: "daily-checkin", site: "jianzhile" };
    await mount(jzl, [], false, { templates: [] });
    const jzlLogo = host.querySelector<HTMLElement>(".task-identity .site-logo")!;
    expect(jzlLogo.querySelector("img")!.getAttribute("src")).toBe(arSrc);
    expect(jzlLogo.style.getPropertyValue("--site-logo-ring")).not.toBe(arRing);
    expect(arLogo.classList.contains("is-ring")).toBe(true);
    expect(jzlLogo.classList.contains("is-ring")).toBe(true);
  });

  it("刷步与 Zepp 账号显示 Zepp 官方标识，云端任务沿用原图块", async () => {
    await mount(zeppTask);
    expect(host.querySelector<HTMLImageElement>(".task-identity .site-logo img")!.getAttribute("src"))
      .toMatch(/^data:image\/png/);
  });

  it("没有官方标识的站点回退到原有线条图块", async () => {
    const relayTask = checkinTask({ template: relay.id });
    await mount(relayTask, [conn({ template: relay.id })], false, { templates: [relay] });
    expect(host.querySelector(".task-identity .site-logo")).toBeNull();
    expect(host.querySelector(".task-identity .task-tile.tile-site-checkin")).not.toBeNull();
  });
});

describe("本机试用的站点签到", () => {
  it("简直了在授权后直接定时核对，保留人工签到入口", async () => {
    const template = "jianzhile.assisted";
    await mount(checkinTask({ template }), [conn({ template, verification: undefined })], false,
      { templates: [{ ...relay, id: template, label: "简直了" }], onSetCloud });
    expect(button("去签到并核对")).toBeDefined();
    expect(host.textContent).not.toContain("跨日并重启");
    await expand();
    expect(host.textContent).toContain("仅支持本机试用");
    expect(button("只查今日状态")).toBeDefined();
  });
  it("SeekAI 即使已验证也不开放云端", async () => {
    const template = "seekai.daily-checkin";
    await mount(checkinTask({ template }), [conn({ template })], false,
      { templates: [{ ...relay, id: template, label: "SeekAI" }], onSetCloud });
    expect(button("执行")).toBeDefined();
    await expand();
    expect(host.textContent).toContain("仅支持本机试用");
    expect(host.querySelector('[aria-label="由云端执行"]')).toBeNull();
  });
});
