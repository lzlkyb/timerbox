import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import type { ProbeReport, SiteTemplate } from "../api";
import {
  answer,
  argsOf,
  backend,
  button,
  calls,
  checkin,
  click,
  config,
  connection,
  emit,
  host,
  input,
  mocks,
  mount,
  press,
  resetBackend,
  settle,
  setupAppTest,
  signed,
  status,
  toast,
  tpl,
  type,
  zepp,
} from "./harness";

setupAppTest();

describe("待核实的签到不再整页横幅提醒", () => {
  it("有待核实签到时不显示顶部横幅，也不在气泡里另算一条", async () => {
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
    expect(host.querySelector(".notice-banner")).toBeNull();
    expect(host.textContent).not.toContain("需要你去站点核对");
  });
});

describe("待核对的签到不需要用户操作", () => {
  const today = "2026-12-15";
  const pendingDay = (over: Record<string, unknown> = {}) => ({
    key: `${tpl.id}|42|${tpl.id}|2026-12-15`,
    task_id: checkin.id,
    site: "AgentRouter",
    account: "ab***wxyz",
    business_day: today,
    trigger: "定时",
    detail: "提交后连接断开",
    acknowledged: false,
    ...over,
  });

  it("待确认的任务卡不再出现人工核对按钮，后台自动核对", async () => {
    vi.setSystemTime(new Date(today + "T12:00:00"));
    backend.config = config({ tasks: [checkin], site_connections: [connection] });
    backend.logs = [{
      id: "r1", time: today + " 09:00:00", task_id: checkin.id, task_name: checkin.name,
      connection_id: connection.id, trigger: "定时", success: 0, failed: 0, results: [],
      checkin: { ...signed, business_day: today, outcome: { code: "needs-verification", detail: "提交后连接断开" } },
    }];
    backend.status = status({
      unverified: [pendingDay()],
      pending_checkins: [pendingDay()],
    });
    await mount();
    expect(button("重新核对")).toBeUndefined();
    expect(button("已核对")).toBeUndefined();
    expect(button("查看结果")).toBeDefined();

    await click("查看结果");
    expect(host.textContent).not.toContain("我已去站点核对");
    expect(host.textContent).toContain("后台会自动核对站点状态");
  });

  it("已经签到成功时，残留的旧待核对登记不会把卡片拖回待处理", async () => {
    vi.setSystemTime(new Date(today + "T18:00:00"));
    backend.config = config({ tasks: [checkin], site_connections: [connection] });
    backend.logs = [{
      id: "r2", time: today + " 17:35:00", task_id: checkin.id, task_name: checkin.name,
      connection_id: connection.id, trigger: "重新核对", success: 1, failed: 0, results: [],
      checkin: { ...signed, business_day: today, outcome: { code: "already-checked-in", evidence: "站点显示今天已签到" } },
    }, {
      id: "r1", time: today + " 09:00:00", task_id: checkin.id, task_name: checkin.name,
      connection_id: connection.id, trigger: "定时", success: 0, failed: 0, results: [],
      checkin: { ...signed, business_day: today, outcome: { code: "needs-verification", detail: "领取结果待核实" } },
    }];
    backend.status = status({
      unverified: [],
      pending_checkins: [pendingDay()],
    });
    await mount();
    expect(button("重新核对")).toBeUndefined();
    expect(button("已核对")).toBeUndefined();
    expect(button("查看结果")).toBeUndefined();
    expect(button("执行")).toBeDefined();
    expect(host.querySelector(".task-result")?.textContent).toContain("已签到");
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

const checkinSchedule = { times: ["09:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 };

describe("新建签到任务", () => {
  it("在同一表单切换类型，不会提前创建任务", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");

    expect(host.querySelector(".task-list > .empty")).toBeNull();
    const form = host.querySelector('[role="dialog"] form')!;
    expect(form.querySelectorAll('[aria-label="任务类型"] button')).toHaveLength(4);
    expect(button("刷步")?.getAttribute("aria-pressed")).toBe("true");
    expect(form.textContent).toContain("执行账号");
    expect(form.textContent).toContain("138***1234");

    await click("站点签到");
    expect(button("站点签到")?.getAttribute("aria-pressed")).toBe("true");
    expect(form.textContent).toContain("登录方式");
    expect(button("上一步")).toBeUndefined();
    expect(calls("add_task")).toHaveLength(0);
    expect(calls("start_site_bind")).toHaveLength(0);

    await click("刷步");
    expect(form.textContent).not.toContain("登录方式");
    expect(form.textContent).toContain("执行账号");
    expect(calls("add_task")).toHaveLength(0);
    expect(host.querySelector(".task-list > .empty")).toBeNull();
  });

  it("任务由后端随绑定一起建：绑定请求带着 newTask，界面不在事件回调里建任务", async () => {
    await mount();
    await click("新建任务");
    await click("站点签到");
    await click("绑定账号并创建");

    expect(argsOf("start_site_bind")).toMatchObject({
      template: tpl.id,
      method: "github",
      newTask: true,
      plan: { schedule: { ...checkinSchedule, jitter_mins: 10 } },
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
    await press([...host.querySelectorAll<HTMLButtonElement>(".task-name")].find(n => n.textContent === "AgentRouter 签到"), "任务详情");
    expect(input('input[aria-label="启用任务 AgentRouter 签到"]')).toBeDefined();
  });

  it("绑定没能开始时表单留着，选到一半的东西不丢", async () => {
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "start_site_bind") throw "已有账号绑定正在进行";
      return answer(name, args);
    });
    await mount();
    await click("新建任务");
    await click("站点签到");
    await click("绑定账号并创建");

    expect(toast()).toContain("已有账号绑定正在进行");
    expect(button("绑定账号并创建")).toBeDefined();
  });

  it("站点公布了备用域名时可以选入口，绑定请求带着选中的那个", async () => {
    backend.templates = [{ ...tpl, alt_origins: ["https://ps.air-outer.com"] }];
    await mount();
    await click("新建任务");
    await click("站点签到");

    const field = [...host.querySelectorAll("label.field")].find(
      (el) => el.querySelector("span")?.textContent === "站点入口",
    );
    const select = field!.querySelector("select")!;
    expect([...select.options].map((o) => o.textContent)).toEqual([
      "agentrouter.org",
      "ps.air-outer.com",
    ]);
    expect(select.value, "默认用主域名").toBe(tpl.origin);

    await act(async () => {
      select.value = "https://ps.air-outer.com";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await click("绑定账号并创建");

    expect(argsOf("start_site_bind")).toMatchObject({
      template: tpl.id,
      method: "github",
      newTask: true,
      origin: "https://ps.air-outer.com",
    });
  });

  it("站点没有备用域名时不出入口选择，绑定请求也不带入口", async () => {
    await mount();
    await click("新建任务");
    await click("站点签到");

    expect(
      [...host.querySelectorAll("label.field")].some(
        (el) => el.querySelector("span")?.textContent === "站点入口",
      ),
    ).toBe(false);
    await click("绑定账号并创建");
    expect(argsOf("start_site_bind").origin).toBeUndefined();
  });
});

describe("添加其它站点", () => {
  const relay: SiteTemplate = {
    id: "custom:relay.example",
    version: 1,
    label: "Relay",
    origin: "https://relay.example",
    action: { Click: {} },
    methods: [{ id: "github", label: "GitHub", verified: false }],
  };
  const report: ProbeReport = {
    origin: "https://relay.example",
    kind: "new-api",
    label: "Relay",
    version: "v1.2.3",
    login_methods: [
      { id: "github", label: "GitHub", enabled: true },
      { id: "linuxdo", label: "Linux DO", enabled: false },
    ],
    checkin: "independent",
    quota_per_unit: 500_000,
    notes: ["这个站点开着人机验证。"],
    template: relay,
  };

  function siteSelect(): HTMLSelectElement | null {
    const field = [...host.querySelectorAll("label.field")].find(
      (el) => el.querySelector("span")?.textContent === "签到站点",
    );
    return field?.querySelector("select") ?? null;
  }

  it("填网址识别：结果摆出来；确认后保存的是后端给的草稿，并选中新站点", async () => {
    backend.probe = report;
    await mount();
    await click("新建任务");
    await click("站点签到");
    await click("添加其它站点");
    await type(input('input[placeholder="https://…"]'), "  https://relay.example  ");
    await click("识别");

    expect(argsOf("probe_site").url).toBe("https://relay.example");
    expect(host.textContent).toContain("https://relay.example · 版本 v1.2.3");
    expect(host.textContent).toContain("签到方式：页面上有独立的签到按钮，签完可以回查");
    expect(host.textContent).toContain("Linux DO（未开通）");
    expect(host.textContent).toContain("这个站点开着人机验证。");
    expect(calls("add_checkin_site")).toHaveLength(0);

    await click("添加这个站点");
    expect(argsOf("add_checkin_site").template).toEqual(relay);
    expect(siteSelect()?.value).toBe("custom:relay.example");
    expect(host.textContent).toContain("Relay（自行添加）");
    expect(toast()).toContain("已添加「Relay」");
  });

  it("添加站点请求期间切换任务类型，迟到响应不会重新打开站点表单", async () => {
    backend.probe = report;
    let resolveAdd!: () => void;
    const addPending = new Promise<void>((resolve) => { resolveAdd = resolve; });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "add_checkin_site") {
        await addPending;
        return answer(name, args);
      }
      return answer(name, args);
    });

    await mount();
    await click("新建任务");
    await click("站点签到");
    await click("添加其它站点");
    await type(input('input[placeholder="https://…"]'), "https://relay.example");
    await click("识别");
    await click("添加这个站点");
    await click("人工签到提醒");
    expect(button("创建提醒")).toBeDefined();

    await act(async () => { resolveAdd(); });
    await settle();
    expect(button("创建提醒")).toBeDefined();
    expect(button("绑定账号并创建")).toBeUndefined();
    expect(siteSelect()).toBeNull();
  });

  it("识别不了就说清楚原因，不留下可以点「添加」的半截结果", async () => {
    backend.probeError = "192.168.1.4 不是公网域名，不能添加";
    await mount();
    await click("新建任务");
    await click("站点签到");
    await click("添加其它站点");
    await type(input('input[placeholder="https://…"]'), "https://192.168.1.4");
    await click("识别");

    expect(host.textContent).toContain("不是公网域名，不能添加");
    expect(button("添加这个站点")).toBeUndefined();
    expect(calls("add_checkin_site")).toHaveLength(0);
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
    await press([...host.querySelectorAll<HTMLButtonElement>(".task-name")].find(n => n.textContent === "AgentRouter 签到"), "任务详情");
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
    resetBackend({
      config: config({ tasks: [zepp, { ...checkin, connection: "gone" }] }),
      status: status(),
      templates: [two],
      probe: null,
      probeError: null,
    });
    await mount();
    await click("绑定账号");

    // 表单出来了：是给这个任务绑账号，不是新建任务
    expect(button("绑定账号并创建")).toBeUndefined();
    expect(button("添加其它站点")).toBeUndefined();
    await click("LinuxDO");
    await press(host.querySelector<HTMLButtonElement>("form.checkin-form button[type=submit]"), "绑定账号");

    expect(argsOf("start_site_bind")).toMatchObject({ method: "linuxdo", task: "site-checkin" });
  });
});

describe("AgentRouter 账号密码直连", () => {
  it("自动领取只填账号密码，不再要求用户找访问令牌", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "agentrouter-claim"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await type(input('input[name="alias"]'), "主账号");
    // 这三个输入框都已经不存在了：用户看得到的是账号和密码
    expect(host.querySelector('input[name="accountId"]')).toBeNull();
    expect(host.querySelector('input[name="access"]')).toBeNull();
    await type(input('input[name="login"]'), "me@example.org");
    await type(input('input[name="password"]'), " test-password ");
    await click("验证并创建任务");
    expect(argsOf("bind_daily_login")).toMatchObject({
      site: "agentrouter-claim", alias: "主账号", login: "me@example.org", password: " test-password ", strategy: "token",
    });
    expect(calls("bind_daily")).toHaveLength(0);
    // 密码不进任务配置
    expect(JSON.stringify(backend.config)).not.toMatch(/test-password/);
    expect(backend.config.tasks[0]).toMatchObject({ site: "agentrouter-claim", cloud: false });
  });
  it("两个账号分别创建只读任务，不把密码写进任务配置", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    for (const [index, id] of ["42", "43"].entries()) {
      await click("新建任务");
      await click("后台自动签到");
      const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
      await act(async () => { select.value = "agentrouter"; select.dispatchEvent(new Event("change", { bubbles: true })); });
      expect(host.textContent).toContain("不领取");
      expect(host.textContent).not.toContain("切换云端时才会上传");
      await type(input('input[name="alias"]'), "账号" + id);
      await type(input('input[name="login"]'), "user" + id + "@example.org");
      await type(input('input[name="password"]'), "pw-" + id);
      await click("验证并创建任务");
      expect(argsOf("bind_daily_login", index)).toMatchObject({
        site: "agentrouter", alias: "账号" + id, login: "user" + id + "@example.org", password: "pw-" + id,
      });
    }
    expect(backend.config.tasks.map(t => t.kind === "daily-checkin" && t.site)).toEqual(["agentrouter", "agentrouter"]);
    expect(JSON.stringify(backend.config)).not.toContain("pw-");
    expect(calls("bind_checkin")).toHaveLength(0);
  });
  it("选保存密码时把策略一起传下去", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "agentrouter"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    const strategy = host.querySelector<HTMLInputElement>('input[name="strategy"][value="password"]')!;
    expect(strategy).not.toBeNull();
    await act(async () => { strategy.click(); });
    await type(input('input[name="alias"]'), "只读账号");
    await type(input('input[name="login"]'), "me@example.org");
    await type(input('input[name="password"]'), "pw");
    await click("验证并创建任务");
    expect(argsOf("bind_daily_login")).toMatchObject({ strategy: "password" });
  });
  it("已下线的简直了 / SeekAI 不能再从后台自动签到里选", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const options = [...host.querySelectorAll<HTMLOptionElement>(".checkin-form select option")].map((o) => o.value);
    expect(options).not.toContain("jianzhile");
    expect(host.textContent).not.toContain("简直了");
  });

  it("更新已有账号密码授权时不替换原计划", async () => {
    backend.config = config({
      tasks: [{ id: "daily-ar", kind: "daily-checkin", site: "agentrouter", name: "AgentRouter 主号", enabled: true, cloud: false, schedule: checkinSchedule }],
    });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const siteSelect = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { siteSelect.value = "agentrouter"; siteSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    const taskSelect = host.querySelectorAll<HTMLSelectElement>(".checkin-form select")[1];
    await act(async () => { taskSelect.value = "daily-ar"; taskSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    const strategy = host.querySelector<HTMLInputElement>('input[name="strategy"][value="password"]')!;
    await act(async () => { strategy.click(); });
    await type(input('input[name="login"]'), "me@example.org");
    await type(input('input[name="password"]'), "pw");
    await click("验证并更新授权");

    expect(argsOf("bind_daily_login")).toMatchObject({ target: "daily-ar", login: "me@example.org" });
    expect(argsOf("bind_daily_login").plan).toBeUndefined();
  });

  it("更新已有星驰授权时不替换原计划", async () => {
    backend.config = config({
      tasks: [{ id: "daily-xc", kind: "daily-checkin", site: "xingchi", name: "星驰主号", enabled: true, cloud: false, schedule: checkinSchedule }],
    });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const siteSelect = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { siteSelect.value = "xingchi"; siteSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    const taskSelect = host.querySelectorAll<HTMLSelectElement>(".checkin-form select")[1];
    await act(async () => { taskSelect.value = "daily-xc"; taskSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    await click("重新登录并更新");
    await settle();
    await settle();

    expect(calls("start_xingchi_login")).toHaveLength(1);
    expect(argsOf("commit_xingchi_login")).toMatchObject({ state: "xc-1", target: "daily-xc", alias: "" });
    expect(argsOf("commit_xingchi_login").plan).toBeUndefined();
  });
});

describe("WorkBuddy 后台签到", () => {
  it("走官方登录：点一下登录，浏览器登完就自动保存，不用填令牌也不用再点确认", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    // 令牌输入框已经不在了：用户只点登录
    expect(host.querySelector('input[name="access"]')).toBeNull();
    // 新建时可直接调整时间，昵称和名称在更多设置里。
    expect(host.querySelector('input[name="alias"]')).toBeNull();
    expect(host.querySelector(".create-name")).toBeNull();
    expect(host.querySelector(".create-time .time-chip")?.textContent).toBe("09:00");
    expect(host.querySelector(".create-preview")?.textContent).toContain("每天");

    await click("登录 WorkBuddy");
    expect(argsOf("start_workbuddy_login")).toEqual({ site: "workbuddy" });
    // 轮询拿到结果后自动保存，不再需要用户点第二次
    await settle();
    await settle();
    expect(argsOf("commit_workbuddy_login")).toMatchObject({ site: "workbuddy", state: "st-1", alias: "测试账号" });
    expect(calls("commit_workbuddy_login")).toHaveLength(1);
    expect(host.querySelector(".modal-overlay")).toBeNull();
    expect(backend.config.tasks.map((t) => t.kind === "daily-checkin" && t.site)).toEqual(["workbuddy"]);
    // 凭据不进配置
    expect(JSON.stringify(backend.config)).not.toContain("st-1");
    expect(calls("bind_daily")).toHaveLength(0);
  });

  it("更多设置里的昵称和名称与修改后的执行时间随登录一起生效", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    await click("批量编辑");
    await type(input(".create-time textarea"), "08:45");
    await click("完成编辑");
    await press(host.querySelector(".create-advanced"), "更多设置");
    await type(input('input[name="alias"]'), "主号");
    await type(input(".create-name input"), "早上签到");

    await click("登录 WorkBuddy");
    await settle();
    await settle();
    expect(argsOf("commit_workbuddy_login")).toMatchObject({
      site: "workbuddy",
      state: "st-1",
      alias: "主号",
      plan: { name: "早上签到", schedule: { times: ["08:45"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 } },
    });
    expect(backend.config.tasks[0]).toMatchObject({ name: "早上签到", schedule: { times: ["08:45"] } });
  });

  it("更新已有账号时按钮写「重新登录并更新」，登录完成后更新原任务", async () => {
    backend.config = config({
      tasks: [{ id: "wb-1", kind: "daily-checkin", site: "workbuddy", name: "WorkBuddy · 主号", enabled: true, cloud: false, schedule: checkinSchedule }],
    });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const taskSelect = host.querySelectorAll<HTMLSelectElement>(".checkin-form select")[1];
    await act(async () => { taskSelect.value = "wb-1"; taskSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(button("重新登录并更新")).toBeDefined();
    await click("重新登录并更新");
    await settle();
    await settle();
    // 更新授权时昵称留空，避免把用户起的任务名改成登录账号名
    expect(argsOf("commit_workbuddy_login")).toMatchObject({ target: "wb-1", alias: "" });
  });

  it("登录成功但刷新配置失败时保留弹窗并提示失败", async () => {
    await mount();
    backend.configError = "模拟刷新失败";
    await click("新建任务");
    await click("后台自动签到");
    await click("登录 WorkBuddy");
    await settle();
    await settle();

    expect(host.querySelector(".modal-overlay")).not.toBeNull();
    expect(toast()).toContain("配置刷新失败，请稍后重试");
    expect(toast()).not.toContain("WorkBuddy 账号已保存");
  });

  it("国际版走另一个平台标识，星驰改为应用内授权窗口", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "workbuddy-ai"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await click("登录 WorkBuddy");
    expect(argsOf("start_workbuddy_login")).toEqual({ site: "workbuddy-ai" });
    await settle();
    await settle();
    // 登录完成后弹窗自动收尾；重新打开一次看星驰表单
    if (host.querySelector(".modal-overlay")) await click("取消");
    await click("新建任务");
    await click("后台自动签到");
    const again = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { again.value = "xingchi"; again.dispatchEvent(new Event("change", { bubbles: true })); });
    // 星驰登录挂着人机验证：用户只点一下登录，由应用开授权窗口自己取回续期令牌，
    // 不再需要用户去开发者工具里翻 refresh_token
    expect(host.querySelector('input[name="access"]')).toBeNull();
    expect(host.textContent).toContain("登录星驰");
    expect(host.textContent).not.toContain("refresh_token");
    expect(host.textContent).not.toContain("星驰续期令牌");
  });

  it("星驰走授权窗口：点一下登录，窗口登完就自动保存，不用填令牌也不用再点确认", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "xingchi"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    // 新建时可直接调整时间，昵称和名称在更多设置里。
    expect(host.querySelector('input[name="alias"]')).toBeNull();
    expect(host.querySelector(".create-name")).toBeNull();
    expect(host.querySelector(".create-time .time-chip")?.textContent).toBe("09:00");
    expect(host.querySelector(".create-preview")?.textContent).toContain("每天");

    await click("登录星驰");
    expect(calls("start_xingchi_login")).toHaveLength(1);
    await settle();
    await settle();
    expect(argsOf("commit_xingchi_login")).toMatchObject({ state: "xc-1", alias: "xc@example.org" });
    expect(calls("commit_xingchi_login")).toHaveLength(1);
    expect(host.querySelector(".modal-overlay")).toBeNull();
    expect(backend.config.tasks.map((t) => t.kind === "daily-checkin" && t.site)).toEqual(["xingchi"]);
    // 凭据不进配置
    expect(JSON.stringify(backend.config)).not.toContain("xc-1");
    // 老的 bind_xingchi_login（贴令牌）与 bind_daily 都不该被调用
    expect(calls("bind_xingchi_login")).toHaveLength(0);
    expect(calls("bind_daily")).toHaveLength(0);
  });

  it("星驰高级选项里的昵称、任务名称与执行时点随登录一起生效", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "xingchi"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await press(host.querySelector(".create-advanced"), "高级选项");
    await type(input('input[name="alias"]'), "主号");
    await type(input(".create-name input"), "早上签到");

    await click("登录星驰");
    await settle();
    await settle();
    expect(argsOf("commit_xingchi_login")).toMatchObject({
      state: "xc-1",
      alias: "主号",
      plan: { name: "早上签到", schedule: { times: ["09:00"], weekdays: [0, 1, 2, 3, 4, 5, 6], jitter_mins: 0 } },
    });
    expect(backend.config.tasks[0]).toMatchObject({ name: "早上签到", schedule: { times: ["09:00"] } });
  });

  it("星驰登录失败时提示原因并可以重新登录", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "poll_xingchi_login" && calls("poll_xingchi_login").length === 1) {
        return { status: "failed", reason: "授权窗口已关闭" };
      }
      return answer(name, args);
    });
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "xingchi"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await click("登录星驰");
    await settle();
    await settle();
    expect(toast()).toContain("授权窗口已关闭");
    expect(calls("commit_xingchi_login")).toHaveLength(0);
    expect(button("登录星驰")).toBeDefined();
  });
});

describe("MiniMax Code 后台签到", () => {
  it("走设备授权：浏览器打开确认页显示授权码，确认后自动保存并建任务", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "minimax"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    // 新建时可直接调整时间，昵称和名称在更多设置里。
    expect(host.querySelector('input[name="access"]')).toBeNull();
    expect(host.querySelector('input[name="alias"]')).toBeNull();
    expect(host.querySelector(".create-name")).toBeNull();
    expect(host.textContent).toContain("同一账号只会有一个刷新渠道");

    await click("登录 MiniMax Code");
    expect(calls("start_minimax_login")).toHaveLength(1);
    expect(argsOf("open_minimax_url")).toMatchObject({
      url: "https://account.minimax.cn/oauth2/device/verify?user_code=ABCD12",
    });
    await settle();
    await settle();
    expect(argsOf("commit_minimax_login")).toMatchObject({ state: "mm-1", alias: "mm@example.org" });
    expect(argsOf("commit_minimax_login").target).toBeUndefined();
    expect(calls("commit_minimax_login")).toHaveLength(1);
    expect(host.querySelector(".modal-overlay")).toBeNull();
    expect(backend.config.tasks.map((t) => t.kind === "daily-checkin" && t.site)).toEqual(["minimax"]);
    // 凭据不进配置，也不走手工令牌/密码绑定
    expect(JSON.stringify(backend.config)).not.toContain("mm-1");
    expect(calls("bind_daily")).toHaveLength(0);
    expect(calls("bind_daily_login")).toHaveLength(0);
  });

  it("等待确认时展示授权码，确认页可重新打开", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "poll_minimax_login") return { status: "pending" };
      return answer(name, args);
    });
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "minimax"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await click("登录 MiniMax Code");
    await settle();
    expect(host.textContent).toContain("ABCD12");
    expect(host.textContent).toContain("请在浏览器中确认授权 MiniMax Code");
    const reopen = host.querySelector<HTMLButtonElement>('button[aria-label="重新打开确认页"]')!;
    await press(reopen, "重新打开确认页");
    expect(calls("open_minimax_url")).toHaveLength(2);
    // 取消后回到初始按钮，并通知后端释放会话
    await click("取消");
    expect(calls("cancel_minimax_login").length).toBeGreaterThanOrEqual(1);
    expect(button("登录 MiniMax Code")).toBeDefined();
  });

  it("更新已有 MiniMax 授权时不替换原计划", async () => {
    backend.config = config({
      tasks: [{ id: "daily-mm", kind: "daily-checkin", site: "minimax", name: "MiniMax 主号", enabled: true, cloud: false, schedule: checkinSchedule }],
    });
    await mount();
    await click("新建任务");
    await click("后台自动签到");
    const siteSelect = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { siteSelect.value = "minimax"; siteSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    const taskSelect = host.querySelectorAll<HTMLSelectElement>(".checkin-form select")[1];
    await act(async () => { taskSelect.value = "daily-mm"; taskSelect.dispatchEvent(new Event("change", { bubbles: true })); });
    await click("重新登录并更新");
    await settle();
    await settle();

    expect(calls("start_minimax_login")).toHaveLength(1);
    expect(argsOf("commit_minimax_login")).toMatchObject({ state: "mm-1", target: "daily-mm", alias: "" });
    expect(argsOf("commit_minimax_login").plan).toBeUndefined();
  });

  it("授权失败时提示原因并可以重新登录", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "poll_minimax_login" && calls("poll_minimax_login").length === 1) {
        return { status: "failed", reason: "授权已取消" };
      }
      return answer(name, args);
    });
    await click("新建任务");
    await click("后台自动签到");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => { select.value = "minimax"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await click("登录 MiniMax Code");
    await settle();
    await settle();
    expect(toast()).toContain("授权已取消");
    expect(calls("commit_minimax_login")).toHaveLength(0);
    expect(button("登录 MiniMax Code")).toBeDefined();
  });
});

describe("本机签到提醒", () => {
  it("从四个目标中创建 WorkBuddy 提醒，主动打开后单独确认", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("人工签到提醒");
    const options = [...host.querySelectorAll<HTMLOptionElement>(".checkin-form option")];
    expect(options).toHaveLength(4);
    // 已下线的简直了 / SeekAI 不再出现在提醒目标里
    expect(options.map((o) => o.value)).not.toContain("jianzhile");
    expect(options.map((o) => o.value)).not.toContain("seekai");
    expect(host.textContent).toContain("暂不自动领取");
    await click("创建提醒");
    expect(argsOf("add_manual_checkin")).toEqual({ site: "workbuddy", plan: { schedule: checkinSchedule } });
    expect(calls("start_site_bind")).toHaveLength(0);
    expect(calls("open_workbuddy")).toHaveLength(0);
    expect(host.querySelector<HTMLButtonElement>(".task-location button:last-child")?.disabled).toBe(true);
    await click("去签到");
    expect(calls("open_workbuddy")).toHaveLength(1);
    expect(calls("confirm_manual_checkin")).toHaveLength(0);
    expect(host.textContent).toContain("待手动签到");
    expect(button("我已完成今日签到")).toBeDefined();
    await click("我已完成今日签到");
    expect(argsOf("confirm_manual_checkin")).toEqual({ taskId: "manual-1", day: expect.stringMatching(/^\d{4}-\d{2}-\d{2}$/) });
    expect(host.textContent).toContain("今日已手动确认");
    expect(button("测试提醒")?.disabled).toBe(true);
  });

  it("切换到星驰时展示官网地址，创建时发送目标标识和计划", async () => {
    backend.config = config({ tasks: [] });
    await mount();
    await click("新建任务");
    await click("人工签到提醒");
    const select = host.querySelector<HTMLSelectElement>(".checkin-form select")!;
    await act(async () => {
      select.value = "xingchi";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(host.textContent).toContain("https://xingchiapi.com");
    await click("创建提醒");
    expect(argsOf("add_manual_checkin")).toEqual({ site: "xingchi", plan: { schedule: checkinSchedule } });
    expect(calls("add_checkin_task")).toHaveLength(0);
  });
});

it("其他站点验收中的授权仅可单独执行，不能全部执行", async () => {
  const relay: SiteTemplate = {
    id: "custom:relay.example",
    version: 1,
    label: "Relay",
    origin: "https://relay.example",
    action: { Click: { status: { api: "/api/user/self" } } },
    methods: [{ id: "github", label: "GitHub", verified: false }],
  };
  backend.templates = [tpl, relay];
  backend.config = config({
    tasks: [{ ...checkin, template: relay.id }],
    site_connections: [{ ...connection, template: relay.id, verification: { first_day: "2026-12-13", verified_day: null } }],
  });
  await mount();
  expect(host.textContent).toContain("已验证 1 天");
  expect(button("执行本机任务")?.disabled).toBe(true);
  expect(button("执行")?.disabled).toBe(false);
});

it("AgentRouter 的 GitHub 授权绑定后即可执行，不再卡在等待验收", async () => {
  backend.config = config({
    tasks: [checkin],
    site_connections: [{ ...connection, login_method: "github", verification: { first_day: "2026-12-13", verified_day: null } }],
  });
  await mount();
  expect(host.textContent).not.toContain("已验证 1 天");
  expect(host.textContent).not.toContain("待验证");
  expect(button("执行")?.disabled).toBe(false);
  expect(button("执行本机任务")?.disabled).toBe(false);
});

it("独立签到可以单独查询，不触发任务", async () => {
  backend.templates = [{ ...tpl, action: { Click: { status: { api: "/api/user/checkin" } } } }];
  backend.config = config({ tasks: [checkin], site_connections: [connection] });
  await mount();
  await press(host.querySelector(".expand-task"), "展开设置");
  await click("只查今日状态");
  expect(argsOf("preview_checkin")).toEqual({ taskId: checkin.id });
  expect(calls("run_task")).toHaveLength(0);
  expect(toast()).toContain("今日尚未签到，未提交");
});

