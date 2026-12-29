import { act } from "react";
import { describe, expect, it } from "vitest";
import type { CloudMeta, CloudState } from "../api";
import {
  answer,
  argsOf,
  backend,
  button,
  calls,
  click,
  cloudState,
  config,
  emit,
  host,
  input,
  mocks,
  mount,
  press,
  setupAppTest,
  settle,
  toast,
  type,
  zepp,
} from "./harness";

setupAppTest();

const meta: CloudMeta = {
  service: "timerbox-cloud", version: "0.8.9", api_version: 1, snapshot_schema: 3,
  registration: "open", revision: "abc1234", built_at: "2026-12-15T01:02:03Z",
};

describe("云端控制面", () => {
  it("连接设备后立即执行，等待云端回执期间不能重复提交", async () => {
    backend.config = config({ tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({ logged_in: true, paired: false, account_email: "a@example.com" });
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    mocks.invoke.mockImplementation(async (name, args) => {
      if (name === "trigger_cloud_task") await pending;
      return answer(name, args);
    });
    await mount();
    await click("执行");
    await click("连接此设备");
    expect(calls("trigger_cloud_task")).toHaveLength(1);
    expect(button("查看进度")).toBeDefined();
    expect(button("执行")).toBeUndefined();
    await act(async () => { finish(); });
    await settle();
    expect(button("执行")?.disabled).toBe(false);
  });

  it("读取连接期间本地可执行，状态明确后点云端只提交一次", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    let ready!: (state: CloudState) => void;
    let finish!: () => void;
    const state = new Promise<CloudState>((resolve) => { ready = resolve; });
    const saving = new Promise<void>((resolve) => { finish = resolve; });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "get_cloud_state") return state;
      if (name === "set_task_cloud") await saving;
      return answer(name, args);
    });
    await mount();
    const target = host.querySelector<HTMLButtonElement>(".task-location button:last-child")!;
    expect(button("执行")?.disabled).toBe(false);
    expect(target.disabled).toBe(true);
    await act(async () => { ready(cloudState({ logged_in: true, paired: true })); });
    await click("本地");
    await press(target, "切换到云端");
    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("确认切换到云端");
    expect(target.disabled).toBe(true);
    expect(button("执行")?.disabled).toBe(true);
    await press(target, "重复点击");
    expect(calls("set_task_cloud")).toHaveLength(1);
    expect(calls("cloud_login")).toHaveLength(0);
    await act(async () => { finish(); });
    await settle();
    expect(target.getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelector('.task-filter [aria-pressed="true"]')?.textContent).toBe("全部");
  });

  it("登录失败保留原任务和邮箱，清空密码，取消后不执行切换", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "cloud_login") throw "密码不正确";
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".task-location button:last-child"), "切换到云端");
    await type(input('dialog input[type="email"]'), "a@example.com");
    await type(input('dialog input[type="password"]'), "bad-password");
    await click("登录并继续");
    expect(host.querySelector('dialog [role="alert"]')?.textContent).toBe("密码不正确");
    expect(input('dialog input[type="email"]').value).toBe("a@example.com");
    expect(input('dialog input[type="password"]').value).toBe("");
    await click("取消");
    expect(calls("set_task_cloud")).toHaveLength(0);
    expect(backend.config.tasks[0].cloud).toBe(false);
  });

  it("切回本地后清理云端失败，在收起的卡片上保留后端说明", async () => {
    backend.config = config({ tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({ paired: true });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      const result = await answer(name, args);
      if (name === "set_task_cloud") throw "服务器上的凭据没有删掉，已改为在这台电脑上执行";
      return result;
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".task-location button:first-child"), "切回本地");
    await click("确认切回本地");
    expect(host.querySelector("dialog")).toBeNull();
    expect(host.querySelector('.task-location [aria-pressed="false"]')?.textContent).toBe("本地");
    expect(host.querySelector('.task [role="alert"]')?.textContent).toContain("凭据没有删掉");
  });

  it("任务卡原地打开首次连接面板，取消后不切换也不离开计划页", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    await mount();
    const location = host.querySelector<HTMLButtonElement>('.task-location button');
    await press(location, "任务执行位置");

    expect(host.querySelector(".location-dialog[open]")).not.toBeNull();
    expect(host.querySelector<HTMLElement>("#view-plan")?.hidden).toBe(false);
    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("取消");
    expect(host.querySelector(".location-dialog")).toBeNull();
    expect(host.querySelector('.task-location [aria-pressed="false"]')?.textContent).toContain("本地");
  });

  it("切回本地前说明影响；取消不变，更改后仅提交一次", async () => {
    backend.config = config({ tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({ paired: true, logged_in: true, device_id: 1 });
    await mount();
    await press(host.querySelector<HTMLButtonElement>('.task-location button'), "云端位置");
    expect(host.textContent).toContain("将由这台电脑按原计划执行");
    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("取消");
    expect(host.querySelector('.task-location [aria-pressed="true"]')?.textContent).toContain("云端");

    await press(host.querySelector<HTMLButtonElement>('.task-location button'), "云端位置");
    await click("确认切回本地");
    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: false });
    expect(host.querySelector('.task-location [aria-pressed="false"]')?.textContent).toContain("本地");
  });

  it("云端账号下其他设备的任务并入主列表，当前设备镜像不重复显示", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, device_id: 1, account_email: "a@example.com" });
    backend.cloudDashboard = {
      email: "a@example.com",
      is_admin: false,
      tasks: [
        { local_id: "zepp-step", kind: "zepp-step", name: "当前设备镜像", executor: "cloud", enabled: true, schedule: { times: ["08:30"] }, device_id: 1, device_name: "测试机", updated_at: 1 },
        { local_id: "remote-step", kind: "zepp-step", name: "另一台电脑的刷步", executor: "cloud", enabled: true, schedule: { times: ["09:00"] }, device_id: 2, device_name: "办公室电脑", updated_at: 1 },
      ],
      devices: [],
      runs: [],
      jobs: [],
    };
    await mount();
    expect(host.textContent).toContain("另一台电脑的刷步");
    expect(host.textContent).not.toContain("当前设备镜像");
    expect(host.textContent).toContain("办公室电脑");

    await click("计划");
    const cloudFilter = [...host.querySelectorAll<HTMLButtonElement>(".task-filter button")].find((button) => button.textContent === "云端");
    await press(cloudFilter, "云端筛选");
    expect(host.textContent).toContain("另一台电脑的刷步");
    expect(calls("trigger_remote_cloud_task")).toHaveLength(0);
    const remoteRun = host.querySelector<HTMLButtonElement>(".remote-task .task-actions button");
    await press(remoteRun, "远程任务执行");
    expect(argsOf("trigger_remote_cloud_task")).toEqual({ deviceId: 2, id: "remote-step" });
  });

  it("本地启动不要求云端登录；切换云端任务时才打开登录面板", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    await mount();
    expect(calls("cloud_login")).toHaveLength(0);
    expect(calls("get_app_cloud_dashboard")).toHaveLength(0);

    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();

    expect(calls("cloud_login")).toHaveLength(0);
    expect(host.textContent).toContain("登录 TimerBox 云端");
  });

  it("登录后回到原任务并完成云端切换", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();

    await type(host.querySelector<HTMLInputElement>('.cloud-login-card input[type="email"]')!, "a@example.com");
    await type(host.querySelector<HTMLInputElement>('.cloud-login-card input[type="password"]')!, "password-123");
    expect(host.querySelector<HTMLInputElement>('.cloud-login-card input[type="email"]')!.value).toBe("a@example.com");
    expect(host.querySelector<HTMLInputElement>('.cloud-login-card input[type="password"]')!.value).toBe("password-123");
    expect(button("登录并继续")?.disabled).toBe(false);
    await click("登录并继续");

    expect(argsOf("cloud_login")).toMatchObject({ email: "a@example.com", password: "password-123" });
    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("确认切换到云端");
    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: true });
    expect(host.textContent).toContain("改由云端执行");
  });

  it("云端开放注册时展示注册入口，验证码注册后直接登录并完成切换", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    mocks.invoke.mockImplementation((name, args) => {
      if (name === "test_cloud") return Promise.resolve({ ...meta, register_open: true });
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();

    await click("注册新账号");
    const card = host.querySelector(".cloud-login-card")!;
    expect(card.textContent).toContain("注册 TimerBox 云端账号");
    expect(card.textContent).toContain("免费套餐：10 个任务 · 5 条凭据 · 每天 30 次云端执行");
    await type(card.querySelector<HTMLInputElement>('input[type="email"]')!, "new@example.com");
    await click("发送验证码");
    expect(argsOf("cloud_register_code")).toEqual({ email: "new@example.com" });
    expect(card.textContent).toContain("验证码已发送");

    await type(card.querySelector<HTMLInputElement>('input[placeholder="6 位数字"]')!, "112233");
    // 注册只留一个密码框：先短密码看实时提示，再补到 10 位
    const password = card.querySelector<HTMLInputElement>('input[type="password"]')!;
    expect(card.querySelectorAll('input[type="password"]')).toHaveLength(1);
    await type(password, "short");
    expect(card.textContent).toContain("密码至少 10 位（已输入 5 位）");
    expect(button("注册并继续")?.disabled).toBe(true);
    await type(password, "password-123");
    expect(card.textContent).toContain("密码长度已满足（12 位）");
    // 显示密码开关：默认隐藏，点一下可见
    await act(async () => { card.querySelector<HTMLButtonElement>('button[aria-label="显示密码"]')!.click(); });
    expect(card.querySelector<HTMLInputElement>('input[autocomplete="new-password"]')!.type).toBe("text");
    await act(async () => { card.querySelector<HTMLButtonElement>('button[aria-label="隐藏密码"]')!.click(); });
    expect(card.querySelector<HTMLInputElement>('input[autocomplete="new-password"]')!.type).toBe("password");
    // 未勾选条款时不能提交
    expect(button("注册并继续")?.disabled).toBe(true);
    await act(async () => { card.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(); });
    expect(button("注册并继续")?.disabled).toBe(false);
    await click("注册并继续");

    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("确认切换到云端");
    expect(argsOf("cloud_register")).toEqual({
      email: "new@example.com",
      code: "112233",
      password: "password-123",
      terms: true,
    });
    expect(argsOf("cloud_register")).not.toHaveProperty("passwordConfirm");
    expect(calls("cloud_login")).toHaveLength(0);
    expect(host.textContent).toContain("改由云端执行");
  });

  it("会员开关打开时注册页展示新免费额度与注册赠送，注册成功后明确提示已赠送 1 个月 Starter", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    backend.cloudMeta = { membership_enabled: true };
    backend.registerGift = {
      granted: true,
      tier: "starter",
      tier_name: "Starter",
      tier_subtitle: "轻享版",
      months: 1,
      end_at: 1_800_604_800,
      active: true,
    };
    mocks.invoke.mockImplementation((name, args) => {
      if (name === "test_cloud") return Promise.resolve({ ...meta, register_open: true, membership_enabled: true });
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();

    await click("注册新账号");
    const card = host.querySelector(".cloud-login-card")!;
    expect(card.textContent).toContain("免费套餐：1 个云端任务 · 3 个云端账号 · 每天 30 次云端执行");
    expect(card.textContent).toContain("新用户注册赠送 1 个月 Starter 会员（轻享版）");
    expect(card.textContent).not.toContain("10 个任务");

    await type(card.querySelector<HTMLInputElement>('input[type="email"]')!, "gift@example.com");
    await click("发送验证码");
    await type(card.querySelector<HTMLInputElement>('input[placeholder="6 位数字"]')!, "112233");
    await type(card.querySelector<HTMLInputElement>('input[type="password"]')!, "password-123");
    await act(async () => { card.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(); });
    await click("注册并继续");

    expect(argsOf("cloud_register")).toMatchObject({ email: "gift@example.com", terms: true });
    // 注册成功提示：既在云端状态消息里，也通过全局 toast 在切换任务后继续可见
    expect(toast()).toContain("注册成功，已赠送 1 个月 Starter 会员（轻享版）");
    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("确认切换到云端");
    expect(host.textContent).toContain("云端执行");
  });

  it("限时体验注册不承诺旧赠礼，取消交接不会上传账号", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    backend.cloudMeta = { register_open: true, membership_enabled: true, trial: {
      state: "eligible", days: 7, tasks: 3, accounts: 3, runs: 15, ai: 10, ends_at: null,
    } };
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".task-location button:last-child"), "切换到云端");
    await click("注册新账号");
    const card = host.querySelector(".cloud-login-card")!;
    expect(card.textContent).toContain("免费体验 7 天");
    expect(card.textContent).not.toContain("赠送 1 个月");
    expect(card.querySelector("details")?.open).toBe(false);
    await click("登录");
    await type(input('dialog input[type="email"]'), "a@example.com");
    await type(input('dialog input[type="password"]'), "password-123");
    await click("登录并继续");
    expect(button("确认切换到云端")).toBeDefined();
    await click("取消");
    expect(calls("set_task_cloud")).toHaveLength(0);
    expect(backend.config.tasks[0].cloud).toBe(false);
  });

  it("云端未开放注册时不显示注册入口", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();
    expect(host.textContent).toContain("登录 TimerBox 云端");
    expect(button("注册新账号")).toBeUndefined();
  });

  it("探测注册开关失败时仍保留注册入口，由服务端兜底", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    mocks.invoke.mockImplementation((name, args) => {
      if (name === "test_cloud") return Promise.reject(new Error("网络不可达"));
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();
    expect(button("注册新账号")).toBeDefined();
  });

  it("忘记密码：邮箱验证码重置后直接登录并完成切换", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    mocks.invoke.mockImplementation((name, args) => {
      if (name === "test_cloud") return Promise.resolve({ ...meta, register_open: true });
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();

    await click("忘记密码？");
    const card = host.querySelector(".cloud-login-card")!;
    expect(card.textContent).toContain("找回密码");
    // 找回密码时顶部不再展示登录/注册切换
    expect(button("注册新账号")).toBeUndefined();
    await type(card.querySelector<HTMLInputElement>('input[type="email"]')!, "old@example.com");
    await click("发送验证码");
    expect(argsOf("cloud_password_reset_code")).toEqual({ email: "old@example.com" });
    expect(calls("cloud_register_code")).toHaveLength(0);
    expect(card.textContent).toContain("如果这个邮箱已注册，验证码已经发出");

    await type(card.querySelector<HTMLInputElement>('input[placeholder="6 位数字"]')!, "445566");
    await type(card.querySelector<HTMLInputElement>('input[type="password"]')!, "new-password-1");
    expect(button("重置并登录")?.disabled).toBe(false);
    await click("重置并登录");
    expect(calls("set_task_cloud")).toHaveLength(0);
    await click("确认切换到云端");

    expect(argsOf("cloud_password_reset")).toEqual({
      email: "old@example.com",
      code: "445566",
      password: "new-password-1",
    });
    expect(calls("cloud_login")).toHaveLength(0);
    expect(host.textContent).toContain("改由云端执行");
  });

  it("发码冷却跟着邮箱走：改邮箱后可以立刻重发", async () => {
    backend.config = config({ accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }] });
    backend.cloud = cloudState({ default_is_placeholder: false });
    mocks.invoke.mockImplementation((name, args) => {
      if (name === "test_cloud") return Promise.resolve({ ...meta, register_open: true });
      return answer(name, args);
    });
    await mount();
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
    await act(async () => { input('input[aria-label="由云端执行"]').click(); });
    await settle();
    await click("注册新账号");
    const card = host.querySelector(".cloud-login-card")!;
    const emailInput = card.querySelector<HTMLInputElement>('input[type="email"]')!;
    const codeButton = card.querySelector<HTMLButtonElement>(".cloud-code-row .btn")!;
    await type(emailInput, "wrng@example.com");
    await click("发送验证码");
    expect(codeButton.disabled).toBe(true);
    expect(codeButton.textContent).toContain("后重发");
    // 改对邮箱后冷却不再拦：按钮立刻恢复，服务端按邮箱的限流兜底
    await type(emailInput, "right@example.com");
    expect(codeButton.disabled).toBe(false);
    expect(codeButton.textContent).toBe("发送验证码");
    await act(async () => { codeButton.click(); });
    await settle();
    expect(argsOf("cloud_register_code", 1)).toEqual({ email: "right@example.com" });
  });

  it("默认展示官方地址；测试连接把当前输入交给后端", async () => {
    // 官方服务器已配好（发布包就是这样）：显示地址占位符，并给「恢复默认」
    backend.cloud = cloudState({ default_is_placeholder: false });
    await mount();
    await click("设置");
    await click("云端连接");

    expect(input('input[aria-label="云端服务器"]').placeholder).toBe(
      "https://timerbox.example.com",
    );
    expect(host.textContent).toContain("未连接");
    expect(calls("test_cloud")).toHaveLength(0);

    await click("测试连接");
    expect(argsOf("test_cloud")).toMatchObject({ origin: "" });
    expect(host.textContent).toContain("连接成功：timerbox-cloud 0.1.0");
    expect(host.querySelector(".cloud-msg-success[role='status']")?.textContent).toContain("连接成功");
    expect(host.textContent).toContain("快照协议 2");
    expect(host.textContent).toContain("协议兼容");
    expect(host.textContent).not.toContain("构建时间");
    await type(input("#cloud-origin"), "https://other.example");
    expect(host.textContent).not.toContain("0.1.0");
    expect(host.textContent).not.toContain("协议兼容");
    expect(calls("test_cloud")).toHaveLength(1);
  });

  it("打开设置才读取当前设备的云端版本，断开后清除", async () => {
    backend.cloud = cloudState({ paired: true, origin: "https://paired.example" });
    mocks.invoke.mockImplementation((name, args) => name === "test_cloud" ? Promise.resolve(meta) : answer(name, args));
    await mount();
    expect(calls("test_cloud")).toHaveLength(0);
    await click("设置");
    await click("云端连接");
    expect(argsOf("test_cloud")).toEqual({ origin: backend.cloud.origin });
    expect(host.textContent).toContain("云端版本 0.8.9");
    expect(host.textContent).toContain("API 1");
    expect(host.textContent).toContain("快照协议 3");
    expect(host.textContent).toContain("协议兼容");
    expect(host.textContent).toContain("abc1234");
    expect(host.querySelector<HTMLTimeElement>(".cloud-panel time")?.dateTime).toBe(meta.built_at);
    await click("断开");
    await click("确认断开");
    expect(host.textContent).not.toContain("0.8.9");
    expect(calls("test_cloud")).toHaveLength(1);
  });

  it("自动读取期间切换已连接的服务器，旧响应不能覆盖新版本", async () => {
    backend.cloud = cloudState({ paired: true, origin: "https://a.example" });
    let finish!: (value: CloudMeta) => void;
    const pending = new Promise<CloudMeta>(resolve => { finish = resolve; });
    mocks.invoke.mockImplementation((name, args) => name === "test_cloud" && args.origin === "https://a.example" ? pending : answer(name, args));
    await mount();
    await click("设置");
    await click("云端连接");
    expect(button("同步本机计划")?.disabled).toBe(false);
    backend.cloud = cloudState({ paired: true, origin: "https://b.example" });
    await emit("cloud-handoff", {});
    expect(argsOf("test_cloud", 1)).toEqual({ origin: "https://b.example" });
    await act(async () => { finish(meta); });
    expect(host.textContent).toContain("云端版本 0.1.0");
    expect(host.textContent).not.toContain(meta.revision);
  });

  it.each([
    [{ snapshot_schema: 1 }, "快照协议 1"],
    [{ snapshot_schema: 0 }, "缺少快照协议"],
    [{ snapshot_schema: undefined }, "缺少快照协议"],
    [{ api_version: 2 }, "API 2"],
    [{ service: "other" }, "不是 TimerBox"],
  ] as const)("测试发现协议不兼容时不报连接成功 %o", async (fields, reason) => {
    backend.cloud = cloudState({ origin: "https://test.example" });
    mocks.invoke.mockImplementation((name, args) => name === "test_cloud" ? Promise.resolve({ ...meta, ...fields }) : answer(name, args));
    await mount();
    await click("设置");
    await click("云端连接");
    expect(calls("test_cloud")).toHaveLength(0);
    await click("测试连接");
    expect(host.querySelector(".cloud-panel [role='alert']")?.textContent).toContain(reason);
    expect(host.textContent).not.toContain("连接成功");
    expect(host.textContent).not.toContain("协议兼容");
  });

  it("编辑地址后不显示迟到的测试结果，恢复默认也清掉上次版本", async () => {
    backend.cloud = cloudState({ default_is_placeholder: false, origin: "https://a.example" });
    let finish!: (value: CloudMeta) => void;
    const pending = new Promise<CloudMeta>(resolve => { finish = resolve; });
    mocks.invoke.mockImplementation((name, args) => name === "test_cloud" && args.origin === "https://a.example" ? pending : answer(name, args));
    await mount();
    await click("设置");
    await click("云端连接");
    await click("测试连接");
    await type(input("#cloud-origin"), "https://b.example");
    await act(async () => { finish(meta); });
    expect(host.textContent).not.toContain(meta.version);
    await click("测试连接");
    expect(host.textContent).toContain("0.1.0");
    await click("恢复默认");
    expect(host.textContent).not.toContain("0.1.0");
    expect(calls("test_cloud")).toHaveLength(2);
  });

  it("连接测试失败时以错误提示播报原因", async () => {
    backend.cloudError = "云端地址不可用";
    await mount();
    await click("设置");
    await click("云端连接");

    await click("测试连接");

    expect(host.querySelector(".cloud-msg-error[role='alert']")?.textContent).toContain("云端地址不可用");
  });

  it("失焦保存服务器地址完成后再测试连接，迟到的保存反馈不覆盖测试结果", async () => {
    let resolveSave!: (value: CloudState) => void;
    const savePending = new Promise<CloudState>((resolve) => { resolveSave = resolve; });
    let rejectTest!: (reason: string) => void;
    const testPending = new Promise<never>((_, reject) => { rejectTest = reject; });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "set_cloud_origin") return savePending;
      if (name === "test_cloud") return testPending;
      return answer(name, args);
    });

    await mount();
    await click("设置");
    await click("云端连接");
    const origin = input('input[aria-label="云端服务器"]');
    origin.focus();
    await type(origin, "https://cloud.example");
    await act(async () => { origin.blur(); });
    await settle();
    await click("测试连接");

    expect(calls("set_cloud_origin")).toHaveLength(1);
    expect(calls("test_cloud")).toHaveLength(0);
    await act(async () => { resolveSave(cloudState({ origin: "https://cloud.example" })); });
    await settle();
    expect(argsOf("test_cloud")).toMatchObject({ origin: "https://cloud.example" });

    await act(async () => { rejectTest("云端地址不可用"); });
    await settle();
    expect(host.querySelector(".cloud-msg-error[role='alert']")?.textContent).toContain("云端地址不可用");
  });

  // 开发包与还没配官方服务器的构建会走到这里：不能再把用户往示例域名上引，
  // 那个域名永远不会解析，报出来的 DNS 错误看起来像产品坏了
  it("官方服务器没配时提示填自己的地址，不给「恢复默认」", async () => {
    await mount();
    await click("设置");
    await click("云端连接");

    expect(input('input[aria-label="云端服务器"]').placeholder).toBe("https://你的域名");
    expect(host.textContent).toContain("未内置服务器，请填写 HTTPS 地址。");
    expect(button("恢复默认")).toBeUndefined();
  });

  it("配对成功后显示账号与设备；断开后回到未连接", async () => {
    await mount();
    await click("设置");
    await click("云端连接");
    await type(input('input[aria-label="配对码"]'), "abcd2345");
    await click("连接");

    expect(argsOf("pair_device")).toMatchObject({ origin: "", code: "abcd2345" });
    expect(host.textContent).toContain("a@example.com");
    expect(host.textContent).toContain("测试机");
    expect(host.textContent).toContain("已连接");

    await click("断开");
    expect(calls("unpair_device")).toHaveLength(0);
    expect(host.textContent).toContain("云端服务器上已上传的登录信息和凭据会被删除");
    await click("取消");
    expect(calls("unpair_device")).toHaveLength(0);
    expect(host.textContent).toContain("已连接");

    await click("断开");
    await click("确认断开");
    expect(calls("unpair_device")).toHaveLength(1);
    expect(host.textContent).toContain("未连接");
    expect(host.textContent).not.toContain("a@example.com");
  });

  it("断开时服务器上的凭据没删掉：说明原因，面板照样显示已断开", async () => {
    backend.cloud = cloudState({
      paired: true,
      email: "a@example.com",
      device_name: "测试机",
    });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      // 断开已经完成，只是收尾没做干净：后端走错误通道把没做完的部分报上来
      if (name === "unpair_device") {
        backend.cloud = cloudState();
        throw "已断开，但有 1 份凭据没有从服务器上删掉。请到云端网页手动删除，否则云端还会按原来的计划继续执行";
      }
      return answer(name, args);
    });
    await mount();
    await click("设置");
    await click("云端连接");
    await click("断开");
    await click("确认断开");

    expect(host.textContent).toContain("有 1 份凭据没有从服务器上删掉");
    expect(host.textContent).toContain("未连接");
    expect(host.textContent).not.toContain("测试机");
  });

  it("同步失败时把原因显示在面板里", async () => {
    backend.cloud = cloudState({
      paired: true,
      email: "a@example.com",
      device_name: "测试机",
      last_error: "设备令牌无效或已吊销",
    });
    await mount();
    await click("设置");
    await click("云端连接");

    expect(host.textContent).toContain("设备令牌无效或已吊销");
  });
});

describe("由云端执行", () => {
  const account = { id: "acc-1", user: "a@b.c", password: "", enabled: true };

  function cloudSwitch(): HTMLInputElement {
    return input('input[aria-label="由云端执行"]');
  }

  function alerts(): string[] {
    return [...host.querySelectorAll('.task [role="alert"]')].map((e) => e.textContent ?? "");
  }

  /** 展开「刷步」任务卡：开关在设置里 */
  async function expandZepp() {
    await press(host.querySelector<HTMLButtonElement>(".expand-task"), "展开设置");
  }

  async function flip() {
    await act(async () => { cloudSwitch().click(); });
    await settle();
  }

  it("打开开关：后端收到这个任务的 id，任务标成云端执行，这台电脑上不再运行它", async () => {
    backend.config = config({ accounts: [account] });
    backend.cloud = cloudState({ paired: true, logged_in: true });
    await mount();
    await expandZepp();
    expect(cloudSwitch().checked).toBe(false);

    await flip();
    await click("确认切换到云端");

    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: true });
    expect(cloudSwitch().checked).toBe(true);
    expect(host.querySelector('.task-location [aria-pressed="true"]')?.textContent).toBe("云端");
    expect(button("执行")?.disabled).toBe(false);
    expect(button("执行")?.title).toBe("立即执行这个任务");
    expect(toast()).toContain("改由云端执行");
    expect(alerts()).toEqual([]);

    // 关掉：同一个命令，enabled 为 false
    await flip();
    expect(calls("set_task_cloud")).toHaveLength(1);
    expect(host.querySelector(".location-dialog[open]")).not.toBeNull();
    await click("确认切回本地");
    expect(argsOf("set_task_cloud", 1)).toEqual({ id: "zepp-step", enabled: false });
    expect(cloudSwitch().checked).toBe(false);
    expect(button("执行")?.disabled).toBe(false);
  });

  it("后端拒绝时，原因留在任务卡上，开关不动", async () => {
    backend.config = config({ accounts: [account] });
    backend.cloud = cloudState({ paired: true, logged_in: true });
    backend.cloudToggleError = "开启云端执行失败：还没有连接云端";
    await mount();
    await expandZepp();

    await flip();
    await click("确认切换到云端");

    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: true });
    expect(alerts()).toEqual(["开启云端执行失败：还没有连接云端"]);
    expect(cloudSwitch().checked).toBe(false);
  });

  it("云端执行的结果记进日志：刷新列表，不弹提示", async () => {
    await mount();
    const fetched = calls("get_logs").length;
    backend.logs = [
      {
        id: "cloud-7",
        time: "2026-12-12 08:30:05",
        trigger: "云端",
        task_id: "zepp-step",
        task_name: "刷步",
        results: [
          {
            user: "a***c",
            success: true,
            step: null,
            cloud_step: null,
            device: "云端",
            message: "云端执行成功",
            elapsed_ms: 0,
            from_cache: false,
          },
        ],
        success: 1,
        failed: 0,
      },
    ];

    await emit("cloud-runs", null);

    expect(calls("get_logs").length).toBeGreaterThan(fetched);
    await click("执行日志");
    expect(host.textContent).toContain("2026-12-12 08:30:05 · 云端");
    expect(host.textContent).toContain("云端执行成功");
    expect(toast()).toBeNull();
  });

  it("开着云端执行时，卡片上说清云端用的是哪个账号", async () => {
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      creds: [{ task_id: "zepp-step", label: "a***c", current: "a***c" }],
    });
    await mount();
    await expandZepp();

    const line = host.querySelector(".task-cloud-cred")?.textContent ?? "";
    expect(line).toContain("云端使用：a***c");
    expect(line).not.toContain("重新上传");
  });

  it("本地换了账号而云端还是旧的：卡片提示，并给一键重新上传", async () => {
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      creds: [{ task_id: "zepp-step", label: "old***0001", current: "a***c" }],
    });
    await mount();
    await expandZepp();

    const line = () => host.querySelector(".task-cloud-cred")?.textContent ?? "";
    expect(line()).toContain("云端使用：old***0001");
    expect(line()).toContain("本地已换成 a***c");

    await click("重新上传");
    expect(calls("retry_cloud_credentials").length).toBe(1);
    expect(line()).toContain("云端使用：a***c");
    expect(line()).not.toContain("本地已换成");
  });

  it("凭据没传上去：面板说清原因，重新上传成功后这行消失", async () => {
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      cred_error: "「刷步」：连不上云端",
    });
    await mount();
    await click("设置");
    await click("云端连接");

    const line = () => host.querySelector(".cloud-error-row")?.textContent ?? "";
    expect(line()).toContain("云端登录信息没有更新：「刷步」：连不上云端");

    await click("重新上传");
    expect(calls("retry_cloud_credentials").length).toBe(1);
    expect(host.querySelector(".cloud-error-row")).toBeNull();
    expect(host.textContent).toContain("云端登录信息已更新");
  });

  it("云端不再认这台电脑：任务改回本机、连接断开，并说一声", async () => {
    const notice =
      "云端不再认这台电脑（设备已在网页上被吊销，或云端账号被停用）。原来由云端执行的 1 个任务已改回在这台电脑上运行。";
    backend.config = config({ accounts: [account], tasks: [{ ...zepp, cloud: true }] });
    backend.cloud = cloudState({
      paired: true,
      email: "a@example.com",
      device_name: "测试机",
    });
    await mount();
    await expandZepp();
    expect(cloudSwitch().checked).toBe(true);
    expect(button("执行")?.disabled).toBe(false);

    // 后台的同步线程撞上 401：后端已经把任务改回本地、清掉配对，然后通知界面。
    // 这不是用户在界面上做的操作，不提示的话任务就无声无息地换了地方跑。
    backend.config = config({ accounts: [account] });
    backend.cloud = cloudState({ revoked_notice: notice });
    await emit("cloud-revoked", { notice });

    expect(toast()).toContain("云端不再认这台电脑");
    expect(cloudSwitch().checked).toBe(false);
    expect(button("执行")?.disabled).toBe(false);
    await click("设置");
    await click("云端连接");
    expect(host.textContent).toContain("未连接");
    expect(host.querySelector(".cloud-notice")?.textContent).toBe(notice);
  });

  it("被吊销的说明留在面板里，重新连上之后不再显示", async () => {
    backend.cloud = cloudState({ revoked_notice: "设备已被吊销过" });
    await mount();
    await click("设置");
    await click("云端连接");
    expect(host.textContent).toContain("设备已被吊销过");

    await type(input('input[aria-label="配对码"]'), "abcd2345");
    await click("连接");
    expect(host.textContent).not.toContain("设备已被吊销过");
    expect(host.textContent).toContain("已连接");
  });

  it("套餐名额已满：切云端前拦下，弹窗展示当前占用并可去管理名额，任务留在本地", async () => {
    backend.config = config({ accounts: [account] });
    backend.cloud = cloudState({ paired: true, logged_in: true });
    backend.cloudQuota = {
      code: "cloud_task_limit_reached",
      error: "云端任务已达当前套餐上限（1 个），可切换回本地、删除任务或升级会员",
      used: 2,
      limit: 1,
      required_tier: "starter",
    };
    await mount();
    await expandZepp();

    await flip();
    await click("确认切换到云端");

    const dialog = host.querySelector('.location-dialog[open], [role="dialog"][aria-label="云端名额已满"]') ?? host.querySelector('[aria-label="云端名额已满"]');
    expect(host.textContent).toContain("云端任务名额已满");
    expect(host.textContent).toContain("当前占用 2 / 1");
    expect(host.textContent).toContain("Starter（轻享版）");
    expect(button("继续本地执行")).toBeDefined();
    expect(button("管理名额")).toBeDefined();
    expect(button("升级会员")).toBeDefined();
    // 预检拦下了，没有发切换请求，开关也没动
    expect(calls("check_cloud_quota")).toHaveLength(1);
    expect(calls("set_task_cloud")).toHaveLength(0);
    expect(cloudSwitch().checked).toBe(false);
    expect(alerts()).toEqual([]);
    expect(dialog).not.toBeNull();

    // 继续本地执行：关掉弹窗，任务仍按本地执行
    await click("继续本地执行");
    expect(host.textContent).not.toContain("云端任务名额已满");
    expect(cloudSwitch().checked).toBe(false);
    expect(button("执行")?.disabled).toBe(false);

    // 再切一次，点「管理名额」跳到云端中心
    await flip();
    await click("确认切换到云端");
    await click("管理名额");
    expect(host.querySelector("#view-cloud")).not.toBeNull();
    expect(host.textContent).not.toContain("云端任务名额已满");
  });

  it("平台预检没有超限：照常切到云端", async () => {
    backend.config = config({ accounts: [account] });
    backend.cloud = cloudState({ paired: true, logged_in: true });
    await mount();
    await expandZepp();

    await flip();
    await click("确认切换到云端");

    expect(calls("check_cloud_quota")).toHaveLength(1);
    expect(argsOf("set_task_cloud")).toEqual({ id: "zepp-step", enabled: true });
    expect(host.textContent).not.toContain("云端任务名额已满");
  });
});
