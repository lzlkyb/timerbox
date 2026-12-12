import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SiteCheckinTask, SiteConnection, SiteTemplate, TaskConfig } from "./api";
import TaskCard from "./TaskCard";
import { AUTO_DISARM_MS } from "./useTwoStep";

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
    schedule: { times: ["09:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 },
    kind: "site-checkin",
    template: tpl.id,
    connection: "c1",
    ...over,
  };
}

const zeppTask: TaskConfig = {
  id: "zepp-step",
  name: "刷步",
  enabled: true,
  schedule: { times: ["08:30"], weekdays: [0], jitter_mins: 0 },
  kind: "zepp-step",
  min_step: 0,
  max_step: 10000,
  verify: true,
};

function conn(over: Partial<SiteConnection> = {}): SiteConnection {
  return {
    id: "c1",
    template: tpl.id,
    login_method: "github",
    account_label: "ab***wxyz",
    auth_state: "ok",
    paused_tasks: [],
    ...over,
  };
}

let host: HTMLDivElement;
let root: Root;
const onBind = vi.fn();
const onUnbind = vi.fn();
const onNotify = vi.fn();

async function mount(task: TaskConfig, connections: SiteConnection[], binding = false) {
  await act(async () => {
    root.render(
      <TaskCard
        task={task}
        connections={connections}
        templates={[tpl]}
        binding={binding}
        running={false}
        accountCount={0}
        onChange={vi.fn()}
        onCommit={vi.fn()}
        onChangeSchedule={vi.fn()}
        onRun={vi.fn()}
        onRemove={vi.fn()}
        onBind={onBind}
        onUnbind={onUnbind}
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

/** 标签行里的文字：类型、站点授权状态 */
function tags(): (string | undefined)[] {
  return [...host.querySelectorAll(".task-tags > span")].map((e) => e.textContent?.trim());
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  onBind.mockReset();
  onUnbind.mockReset();
  onNotify.mockReset();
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
    expect(tags()).toEqual(["签到", "AgentRouter · ab***wxyz"]);
    expect(button("执行")).toBeDefined();
    expect(button("执行")?.disabled).toBe(false);
    expect(button("绑定账号")).toBeUndefined();
    expect(button("重新授权")).toBeUndefined();
  });

  it("没有授权记录：标「待授权」，执行的位置换成绑定账号", async () => {
    await mount(checkinTask(), []);
    expect(tags()).toEqual(["签到", "待授权"]);
    expect(button("执行")).toBeUndefined();
    await click("绑定账号");
    expect(onBind).toHaveBeenCalledWith(checkinTask(), "bind");
  });

  it("授权失效：标「需重新授权」，引导去重新登录而不是执行", async () => {
    await mount(checkinTask(), [conn({ auth_state: "needs-auth" })]);
    expect(tags()).toEqual(["签到", "需重新授权"]);
    expect(button("执行")).toBeUndefined();
    await click("重新授权");
    expect(onBind).toHaveBeenCalledWith(checkinTask(), "reauth");
  });

  it("授权状态恢复了、但任务还在暂停清单里：仍然算需要重新授权", async () => {
    await mount(checkinTask({ enabled: false }), [conn({ paused_tasks: ["site-checkin"] })]);
    expect(tags()).toContain("需重新授权");
  });

  it("已有绑定在进行：绑定按钮先停下", async () => {
    await mount(checkinTask(), [], true);
    expect(button("绑定账号")?.disabled).toBe(true);
  });

  it("没有可用的授权时，即使任务已暂停也给出绑定入口", async () => {
    await mount(checkinTask({ enabled: false }), []);
    expect(tags()).toContain("已暂停");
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

describe("刷步任务卡不受影响", () => {
  it("没有启用的 Zepp 账号时不能执行，并说明原因", async () => {
    await mount(zeppTask, [conn()]);
    expect(tags()).toEqual(["刷步"]);
    expect(button("执行")?.disabled).toBe(true);
    expect(button("执行")?.title).toBe("先添加并启用账号");
    // 展开后没有站点账号这一栏
    await expand();
    expect(host.textContent).not.toContain("站点账号");
  });
});
