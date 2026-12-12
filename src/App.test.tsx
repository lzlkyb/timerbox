import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AppConfig,
  CheckinResult,
  SiteCheckinTask,
  SiteConnection,
  SiteTemplate,
  Status,
  TaskConfig,
} from "./api";
import App from "./App";

const mocks = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.handlers.set(name, handler);
    return () => { mocks.handlers.delete(name); };
  }),
}));

// jsdom 没有实现滚动：把绑定表单滚到眼前这一步在测试里省掉
Element.prototype.scrollIntoView = () => {};

const tpl: SiteTemplate = {
  id: "agentrouter.daily-login",
  version: 1,
  label: "AgentRouter",
  origin: "https://agentrouter.org",
  action: { Relogin: {} },
  methods: [{ id: "github", label: "GitHub", verified: false }],
};

const zepp: TaskConfig = {
  id: "zepp-step",
  name: "刷步",
  enabled: true,
  schedule: { times: ["08:30"], weekdays: [1], jitter_mins: 0 },
  kind: "zepp-step",
  min_step: 100,
  max_step: 200,
  verify: true,
};

const checkin: SiteCheckinTask = {
  id: "site-checkin",
  name: "AgentRouter 签到",
  enabled: true,
  schedule: { times: ["09:00"], weekdays: [1], jitter_mins: 0 },
  kind: "site-checkin",
  template: tpl.id,
  connection: "c1",
};

const connection: SiteConnection = {
  id: "c1",
  template: tpl.id,
  login_method: "github",
  account_label: "ab***wxyz",
  auth_state: "ok",
  paused_tasks: [],
};

function config(over: Partial<AppConfig> = {}): AppConfig {
  return {
    schema: 2,
    accounts: [],
    tasks: [zepp],
    sleep_gap_secs: 15,
    autostart: true,
    site_connections: [],
    ...over,
  };
}

function status(over: Partial<Status> = {}): Status {
  return {
    next_run: "明天 08:30",
    last: null,
    tasks: [],
    binding: null,
    running: null,
    unverified: [],
    config_notes: [],
    config_readonly: false,
    ...over,
  };
}

const signed: CheckinResult = {
  site: "AgentRouter",
  template_id: tpl.id,
  template_version: 1,
  adapter_version: "p0",
  login_method: "github",
  account: "ab***wxyz",
  business_day: "2026-12-12",
  outcome: { code: "checked-in", receipt: "checked_in=true" },
  elapsed_ms: 1200,
};

/** 假后端手里的东西。测试改它，就相当于后端那边的状态变了。 */
let backend: { config: AppConfig; status: Status; templates: SiteTemplate[] };

let host: HTMLDivElement;
let root: Root;

/** 等挂着的 promise 都落定。只让出微任务，真计时器假计时器下都能用。 */
async function settle() {
  for (let i = 0; i < 6; i++) {
    await act(async () => { await Promise.resolve(); });
  }
}

async function mount() {
  await act(async () => { root.render(<App />); });
  await settle();
}

async function emit(name: string, payload: unknown) {
  const handler = mocks.handlers.get(name);
  expect(handler, `没有订阅事件：${name}`).toBeDefined();
  await act(async () => { handler!({ payload }); });
  await settle();
}

function button(text: string): HTMLButtonElement | undefined {
  return [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
}

async function press(target: HTMLButtonElement | undefined | null, what: string) {
  expect(target, `找不到按钮：${what}`).toBeDefined();
  await act(async () => { target!.click(); });
  await settle();
}

async function click(text: string) {
  await press(button(text), text);
}

function input(selector: string): HTMLInputElement {
  const found = host.querySelector<HTMLInputElement>(selector);
  expect(found, `找不到输入框：${selector}`).not.toBeNull();
  return found!;
}

/** 像用户那样往输入框里打字：走 React 监听的 input 事件 */
async function type(field: HTMLInputElement, value: string) {
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function toast(): string | null {
  return host.querySelector(".toast")?.textContent ?? null;
}

function calls(name: string) {
  return mocks.invoke.mock.calls.filter(([n]) => n === name);
}

/** 一次命令调用的参数 */
function argsOf(name: string, index = 0): Record<string, unknown> {
  const call = calls(name)[index];
  expect(call, `后端没有收到命令：${name}`).toBeDefined();
  return call[1] as Record<string, unknown>;
}

/** 假后端对每条命令的回答 */
async function answer(name: string, args: Record<string, unknown>): Promise<unknown> {
  switch (name) {
    case "get_config":
      return JSON.parse(JSON.stringify(backend.config));
    case "get_status":
      return JSON.parse(JSON.stringify(backend.status));
    case "get_update_state":
      return {
        phase: "idle",
        info: null,
        downloaded: 0,
        total: 0,
        cached: false,
        error: null,
        errorKind: null,
      };
    case "get_logs":
      return [];
    case "list_checkin_templates":
      return backend.templates;
    case "acknowledge_checkin":
      backend.status = { ...backend.status, unverified: [] };
      return true;
    case "add_checkin_task":
      return "site-checkin";
    case "remove_task":
      backend.config = {
        ...backend.config,
        tasks: backend.config.tasks.filter((t) => t.id !== args.taskId),
      };
      return null;
    default:
      return null;
  }
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  localStorage.clear();
  backend = { config: config(), status: status(), templates: [tpl] };
  mocks.invoke.mockReset().mockImplementation(answer);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  vi.useRealTimers();
  await act(async () => { root.unmount(); });
  host.remove();
  mocks.handlers.clear();
});

describe("后台重新读配置时不抹掉没提交的输入", () => {
  it("任务名敲到一半时一次签到跑完：名字还在，后端那边的改动也跟上", async () => {
    backend.config = config({ tasks: [zepp, checkin] });
    await mount();
    await type(input('input[aria-label="任务名称"]'), "敲到一半的名字");

    // 签到跑完，后端那边的配置也变了（这里拿「刷步任务被停用」代替）
    backend.config = config({ tasks: [{ ...zepp, enabled: false }, checkin] });
    await emit("run-complete", {
      task_id: "site-checkin",
      task_name: "AgentRouter 签到",
      trigger: "定时",
      success: 1,
      failed: 0,
      results: [],
      checkin: signed,
    });

    expect(input('input[aria-label="任务名称"]').value).toBe("敲到一半的名字");
    // 开关不归这次编辑管：后端停用了它，界面上就是停用的
    expect(input('input[aria-label="启用任务 敲到一半的名字"]').checked).toBe(false);
  });

  it("密码敲到一半时后台重读配置：输入框不会被清空", async () => {
    // 密码不下发：后端读回来的永远是空串
    backend.config = config({
      accounts: [{ user: "+8613800138000", password: "", enabled: true }],
      tasks: [zepp, checkin],
    });
    await mount();
    await type(input(".inline-pwd"), "new-secret");

    await emit("run-complete", {
      task_id: "site-checkin",
      task_name: "AgentRouter 签到",
      trigger: "定时",
      success: 1,
      failed: 0,
      results: [],
      checkin: signed,
    });

    expect(input(".inline-pwd").value).toBe("new-secret");
  });

  it("没有在编辑时，后端的改动照常显示出来", async () => {
    backend.config = config({ tasks: [zepp, checkin] });
    await mount();

    backend.config = config({ tasks: [{ ...zepp, name: "后端改的名字" }, checkin] });
    await emit("run-complete", {
      task_id: "site-checkin",
      task_name: "AgentRouter 签到",
      trigger: "定时",
      success: 1,
      failed: 0,
      results: [],
      checkin: signed,
    });

    expect(input('input[aria-label="任务名称"]').value).toBe("后端改的名字");
  });
});

describe("删除任务要两段确认", () => {
  it("连点两下不会真的删掉：第二下落在「确认删除」上，但不算确认", async () => {
    await mount();
    vi.useFakeTimers();
    try {
      await press(host.querySelector('button[title="删除任务"]'), "删除任务");
      await press(button("确认删除"), "确认删除");
      expect(calls("remove_task")).toHaveLength(0);
      // 还停在待确认：隔一会儿再点才是有意的
      expect(button("确认删除")).toBeDefined();

      await act(async () => { vi.advanceTimersByTime(700); });
      await press(button("确认删除"), "确认删除");
      expect(calls("remove_task")).toHaveLength(1);
      expect(backend.config.tasks).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("结果待核实的签到常驻提醒", () => {
  it("列出来，点「已核对」告诉后端，提醒随之消失", async () => {
    const day = {
      key: `${tpl.id}|42|daily|2026-12-11`,
      site: "AgentRouter",
      account: "ab***wxyz",
      business_day: "2026-12-11",
      trigger: "定时",
      detail: "提交后连接断开",
    };
    backend.status = status({ unverified: [day] });
    await mount();
    expect(host.textContent).toContain("有 1 次签到结果需要你去站点核对");
    expect(host.textContent).toContain("2026-12-11");

    await click("已核对");

    expect(argsOf("acknowledge_checkin")).toEqual({ key: day.key });
    expect(host.textContent).not.toContain("需要你去站点核对");
  });

  it("没有待核实的就不出现", async () => {
    await mount();
    expect(host.querySelector(".notice-banner")).toBeNull();
  });
});

describe("读配置时出的状况", () => {
  it("读不出来：红条说明这次运行的修改不会保存", async () => {
    backend.status = status({
      config_notes: ["配置文件读不出来（被占用）。为避免覆盖原有数据，这次运行的修改不会保存"],
      config_readonly: true,
    });
    await mount();

    const banner = host.querySelector<HTMLElement>(".notice-banner.notice-danger");
    expect(banner?.textContent).toContain("这次运行的修改不会保存");
    expect(banner?.textContent).toContain("被占用");
  });
});

describe("有授权、没有任务的站点账号", () => {
  it("列在任务列表底下，可以直接给它建任务", async () => {
    backend.config = config({ site_connections: [connection] });
    await mount();

    expect(host.textContent).toContain("已授权、但没有任务在用的站点账号");
    await click("创建签到任务");

    expect(argsOf("add_checkin_task")).toEqual({
      name: "",
      template: tpl.id,
      connection: "c1",
    });
  });

  it("有任务在用的授权不会出现在这里", async () => {
    backend.config = config({ tasks: [zepp, checkin], site_connections: [connection] });
    await mount();

    expect(host.textContent).not.toContain("已授权、但没有任务在用的站点账号");
  });
});

describe("新建签到任务", () => {
  it("任务由后端随绑定一起建：绑定请求带着 newTask，界面不在事件回调里建任务", async () => {
    await mount();
    await click("新建任务");
    await click("签到");
    await click("绑定账号并创建");

    expect(argsOf("start_site_bind")).toMatchObject({
      template: tpl.id,
      method: "github",
      newTask: true,
    });

    // 主窗口在绑定期间被关掉、完成事件丢了也没关系：任务已经随授权记录落盘
    backend.config = config({ tasks: [zepp, checkin], site_connections: [connection] });
    await emit("site-bind-complete", {
      ok: true,
      template: tpl.id,
      site: "AgentRouter",
      connection: "c1",
      account: "ab***wxyz",
      receipt: signed.outcome,
      created: true,
      task: "site-checkin",
    });

    expect(calls("add_checkin_task")).toHaveLength(0);
    expect(toast()).toContain("已创建「AgentRouter 签到」任务");
    expect(input('input[aria-label="启用任务 AgentRouter 签到"]')).toBeDefined();
  });

  it("绑定没能开始时表单留着，选到一半的东西不丢", async () => {
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "start_site_bind") throw "已有账号绑定正在进行";
      return answer(name, args);
    });
    await mount();
    await click("新建任务");
    await click("签到");
    await click("绑定账号并创建");

    expect(toast()).toContain("已有账号绑定正在进行");
    expect(button("绑定账号并创建")).toBeDefined();
  });
});

describe("从任务卡片绑定账号", () => {
  it("任务是被用户自己暂停的：绑定后说一声它还是暂停的", async () => {
    const paused = { ...checkin, enabled: false, connection: "gone" };
    backend.config = config({ tasks: [zepp, paused] });
    await mount();
    await click("绑定账号");
    expect(argsOf("start_site_bind")).toMatchObject({ task: "site-checkin" });

    backend.config = config({ tasks: [zepp, paused], site_connections: [connection] });
    await emit("site-bind-complete", {
      ok: true,
      template: tpl.id,
      site: "AgentRouter",
      connection: "c1",
      account: "ab***wxyz",
      task: "site-checkin",
    });

    expect(toast()).toContain("仍是暂停状态");
  });

  it("任务是被应用暂停的：重新授权后它回来了，不用多解释", async () => {
    backend.config = config({
      tasks: [zepp, { ...checkin, enabled: false }],
      site_connections: [{ ...connection, auth_state: "needs-auth", paused_tasks: ["site-checkin"] }],
    });
    await mount();
    await click("重新授权");

    backend.config = config({ tasks: [zepp, checkin], site_connections: [connection] });
    await emit("site-bind-complete", {
      ok: true,
      reauth: true,
      template: tpl.id,
      site: "AgentRouter",
      connection: "c1",
      account: "ab***wxyz",
      task: "site-checkin",
    });

    expect(toast()).not.toContain("仍是暂停状态");
    expect(input('input[aria-label="启用任务 AgentRouter 签到"]').checked).toBe(true);
  });

  it("站点有好几种登录方式时让人挑，不替他定第一种", async () => {
    const two: SiteTemplate = {
      ...tpl,
      methods: [
        { id: "github", label: "GitHub", verified: false },
        { id: "linuxdo", label: "LinuxDO", verified: false },
      ],
    };
    backend = { config: config({ tasks: [zepp, { ...checkin, connection: "gone" }] }), status: status(), templates: [two] };
    await mount();
    await click("绑定账号");

    // 表单出来了：是给这个任务绑账号，不是新建任务
    expect(button("绑定账号并创建")).toBeUndefined();
    await click("LinuxDO");
    await press(host.querySelector<HTMLButtonElement>("form.checkin-form button[type=submit]"), "绑定账号");

    expect(argsOf("start_site_bind")).toMatchObject({ method: "linuxdo", task: "site-checkin" });
  });
});

describe("正在执行", () => {
  it("主窗口在任务跑到一半时重建：没收到开始事件，也显示执行中", async () => {
    backend.status = status({
      running: { task_id: "zepp-step", task_name: "刷步", kind: "zepp-step" },
    });
    await mount();

    expect(button("执行中…")?.disabled).toBe(true);
  });
});
