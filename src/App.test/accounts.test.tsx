import { act } from "react";
import { expect, it, vi } from "vitest";
import {
  account, answer, argsOf, backend, calls, checkin, click, config, connection, emit, host, input, mocks, mount,
  press, setupAppTest, signed, type, zepp,
} from "./harness";
import { api, type DailyCheckinTask, type RunRecord } from "../api";
import { dayAt } from "../useNow";

setupAppTest();

const page = () => host.querySelector<HTMLElement>("#view-accounts")!;
const search = () => input('#view-accounts input[type="search"]');
const expired = { ...connection, auth_state: "needs-auth" as const };

function dailyTask(id: string, site: DailyCheckinTask["site"], cloud = false): DailyCheckinTask {
  return { ...zepp, id, name: id, kind: "daily-checkin", site, cloud, binding_id: id + "-binding" };
}

const businessDay = () => dayAt(new Date(), "Asia/Shanghai");
const minutes = (minute: string) => businessDay() + " 10:" + minute + ":00";

function dailyReceipt(task: DailyCheckinTask, id: string, properties: Partial<NonNullable<RunRecord["checkin"]>> = {}, binding_id?: string): RunRecord {
  return { id, task_id: task.id, task_name: task.name, binding_id, time: minutes(id.slice(-2)), trigger: binding_id ? "手动" : "云端",
    success: 1, failed: 0, results: [], checkin: { ...signed, site: task.site, template_id: task.site + "-checkin",
      account: "相同昵称", business_day: businessDay(), ...properties } };
}

it("同名账号、晚到旧回执和国内国际版各自归属，云转本保持当前余额", async () => {
  const work = dailyTask("国内工作", "workbuddy", true);
  const personal = dailyTask("国内个人", "workbuddy", true);
  const international = dailyTask("国际工作", "workbuddy-ai", true);
  const key = (task: DailyCheckinTask, code: string) => task.site + ":" + code.repeat(64);
  const keys = new Map([[work.id, key(work, "a")], [personal.id, key(personal, "b")], [international.id, key(international, "a")]]);
  const credits = (remaining: number) => ({ credits: { remaining, at: minutes("00") } });
  const reading = (task: DailyCheckinTask, id: string, remaining: number) => dailyReceipt(task, id, {
    receipt_account_key: keys.get(task.id), balance: credits(remaining),
  });
  const row = (id: string) => [...page().querySelectorAll(".workspace-assets")].find(row => row.querySelector("summary")?.textContent?.includes(id))!;
  backend.config = config({ accounts: [], tasks: [work, personal, international] });
  backend.logs = [reading(work, "w-01", 1111), reading(personal, "p-01", 2222), reading(international, "i-01", 3333),
    dailyReceipt(work, "legacy-09", { balance: credits(9999), account: "旧云账号" })];
  const auth = vi.spyOn(api, "workbuddyLoginState").mockImplementation(async id => ({ days_left: 7, receipt_account_key: keys.get(id) ?? null }));
  try {
    await mount();
    await click("账号");
    for (const [task, value] of [[work, "1,111"], [personal, "2,222"], [international, "3,333"]] as const) {
      expect(row(task.id).querySelector("summary")?.textContent).toContain(value);
      expect(row(task.id).textContent).toContain("本机保留 1 条记录");
    }
    expect(page().querySelector(".account-list")?.textContent).not.toContain("9,999");
    backend.config = { ...backend.config, tasks: [{ ...work, cloud: false }, personal, international] };
    await emit("cloud-handoff", null);
    expect(row(work.id).querySelector("summary")?.textContent).toContain("本机");
    expect(row(work.id).querySelector("summary")?.textContent).toContain("1,111");
    keys.set(work.id, key(work, "c"));
    backend.config = { ...backend.config, daily_bindings: { [work.id]: "new-binding" } };
    await emit("cloud-handoff", null);
    expect(row(work.id).querySelector(".daily-metrics")?.textContent).toBe("暂无可核对回执");
    backend.logs = [...backend.logs, reading(work, "new-02", 4444),
      dailyReceipt(work, "old-09", { receipt_account_key: key(work, "a"), balance: credits(7777), account: "换绑前" }, "new-binding")];
    await emit("cloud-runs", null);
    expect(row(work.id).querySelector("summary")?.textContent).toContain("4,444");
    expect(row(work.id).textContent).toContain("本机保留 1 条记录");
    await type(search(), "换绑前");
    expect(page().querySelector(".account-list")).toBeNull();
    await type(search(), "");
    await act(async () => row(work.id).querySelector("summary")!.click());
    await press(row(work.id).querySelector<HTMLButtonElement>(".workspace-detail .btn:nth-child(2)"), "执行明细");
    expect(host.querySelector("#run-new-02")).not.toBeNull();
    await click("账号");
    await click("统计与历史");
    expect(page().querySelector("#account-history")?.textContent).toContain("旧云账号");
  } finally { auth.mockRestore(); }
});

it("已签无奖励只展示状态，失败后保留真实的零余额，魔搭和星驰收起空余额", async () => {
  const work = dailyTask("工作", "workbuddy");
  const star = dailyTask("星驰", "xingchi");
  const model = dailyTask("魔搭", "modelscope");
  const props = { outcome: { code: "checked-in", receipt: "已确认" } } as const;
  const signedWork = dailyReceipt(work, "ok-01", { ...props, balance: { credits: { remaining: 0, at: minutes("01") } } }, work.binding_id);
  const failedWork = dailyReceipt(work, "failed-02", { outcome: { code: "needs-auth", reason: "授权过期" } }, work.binding_id);
  const claim = (task: DailyCheckinTask, id: string, amount: number) => dailyReceipt(task, id, { ...props, balance: { reward: { amount, unit: "额度" } } }, task.binding_id);
  const ledger = dailyReceipt(model, "model-01", { outcome: { code: "already-checked-in", evidence: "当日签到流水" },
    balance: { reward: { amount: 200, unit: "魔粒" } } }, model.binding_id);
  backend.config = config({ accounts: [], tasks: [work, star, model] });
  backend.logs = [signedWork, failedWork, claim(star, "star-01", 15), claim(star, "star-02", 15), ledger];
  await mount();
  await click("账号");
  const [workRow, starRow, modelRow] = [...page().querySelectorAll(".workspace-assets summary")].map(el => el.textContent ?? "");
  expect(workRow).toMatch(/今日已签到.*剩余积分.*0/);
  expect(workRow).not.toContain("今日获得");
  expect(starRow).toContain("+15 额度");
  expect(starRow).not.toMatch(/余额|剩余积分/);
  expect(modelRow).toContain("+200 魔粒");
  expect(modelRow).not.toMatch(/余额|剩余积分/);
});

it("只读刷新保留签到收益和真实零值，失败保留上次读数，换绑清空", async () => {
  const model = dailyTask("魔搭", "modelscope");
  backend.config = config({ accounts: [], tasks: [model] });
  backend.logs = [dailyReceipt(model, "ms-02", { balance: { reward: { amount: 200, unit: "魔粒" }, available_magicubes: 123 } }, model.binding_id)];
  const refresh = vi.spyOn(api, "refreshDailyBalance").mockResolvedValueOnce({ available_magicubes: 0, after_at: minutes("25") })
    .mockRejectedValueOnce("暂未读到余额，请稍后重试");
  try {
    await mount();
    await click("账号");
    const summary = () => page().querySelector(".workspace-assets summary")!;
    expect(summary().textContent).toContain("123 魔粒");
    await act(async () => (summary() as HTMLElement).click());
    await click("刷新余额");
    expect(refresh).toHaveBeenCalledWith(model.id, model.binding_id, null);
    expect(summary().textContent).toMatch(/200 魔粒.*可用魔粒.*10:25.*0 魔粒/);
    await click("刷新余额");
    expect(page().textContent).toContain("暂未读到余额");
    expect(summary().textContent).toContain("0 魔粒");
    expect(calls("run_task")).toHaveLength(0);
    backend.config = { ...backend.config, daily_bindings: { [model.id]: "replacement" } };
    await emit("cloud-handoff", null);
    expect(summary().textContent).not.toContain("0 魔粒");
  } finally { refresh.mockRestore(); }
});

it("AgentRouter 同昵称按授权编号分别显示美元余额、使用量和当月到账", async () => {
  const other = { ...connection, id: "other" };
  backend.config = config({ accounts: [], tasks: [checkin], site_connections: [connection, other] });
  backend.logs = [connection, other].map((conn, i) => ({ id: conn.id, connection_id: conn.id,
    task_id: checkin.id, task_name: checkin.name, trigger: "手动", time: minutes("01"), results: [], success: 1, failed: 0,
    checkin: { ...signed, template_id: "agentrouter.daily-login", business_day: businessDay(),
      balance: { after: { quota: i ? 0 : 2500000, per_unit: 500000 }, used_quota: 1000000, today_usd: 1, month_usd: 3 } } }));
  await mount();
  await click("账号");
  const [a, b] = [...page().querySelectorAll(".site-account")];
  expect(a.textContent).toContain("今日到账$1.00");
  expect(a.textContent).toContain("本月签到$3.00");
  expect(a.textContent).toContain("累计使用$2.00");
  expect(a.textContent).toContain("$5.00");
  expect(b.textContent).toContain("$0.00");
  expect(b.textContent).not.toContain("$5.00");
});

it("星驰直接上云无需本地签到，回执按执行时绑定匹配，换绑后不复用旧余额", async () => {
  const star = dailyTask("星驰", "xingchi", true);
  backend.config = config({ accounts: [], tasks: [star] });
  backend.logs = [{ ...dailyReceipt(star, "cloud-02", {
    balance: { reward: { amount: 15, unit: "额度" }, remaining_quota: 123.5 },
  }), binding_id: star.binding_id }];
  await mount();
  await click("账号");
  const text = () => page().querySelector(".account-list .workspace-assets summary")?.textContent;
  expect(text()).toContain("+15 额度");
  expect(text()).toContain("123.5 额度");
  backend.config = { ...backend.config, daily_bindings: { [star.id]: "replacement" } };
  await emit("cloud-handoff", null);
  expect(text()).not.toContain("123.5");
  expect(text()).toContain("暂无可核对回执");
});

it("星驰同一绑定改名后保留历史，并接续旧云端同一账号的奖励", async () => {
  const star = dailyTask("星驰", "xingchi", true);
  backend.config = config({ accounts: [], tasks: [star] });
  const old = dailyReceipt(star, "old-00", { account: "A 旧标签" }, star.binding_id);
  const local = dailyReceipt(star, "local-01", {}, star.binding_id);
  const cloud = dailyReceipt(star, "cloud-02", { balance: { reward: { amount: 300, unit: "额度" } } });
  backend.logs = [local, cloud, old];
  await mount();
  await click("账号");
  const row = page().querySelector(".account-list .workspace-assets")!;
  expect(row.querySelector("summary")?.textContent).toContain("+300 额度");
  expect(row.textContent).toContain("本机保留 3 条记录");
});

it("只看异常时，搜索正常刷步账号显示空结果，退出异常筛选保留关键词", async () => {
  backend.config = config({ tasks: [checkin, zepp], site_connections: [expired] });
  await mount();
  await click("账号");
  await click("只看异常");
  await type(search(), "  刷步  ");
  expect(page().querySelector(".account")).toBeNull();
  expect(page().querySelector(".empty")?.textContent).toContain("没有匹配的异常账号");
  await click("查看全部");
  expect(search().value.trim()).toBe("刷步");
  expect(page().querySelector(".account")?.textContent).toContain("138***1234");
  expect(page().querySelector(".site-account")).toBeNull();
  await type(search(), "不存在的任务");
  expect(page().querySelector(".empty")?.textContent).toContain("没有匹配的账号");
  await click("清除搜索");
  expect(search().value).toBe("");
  expect(page().querySelector(".site-account")).not.toBeNull();
});

it("首次使用只有一个添加入口，刷步准备步骤只在选择 Zepp Life 后出现", async () => {
  backend.config = config({ accounts: [], tasks: [] });
  await mount();
  await click("账号");
  expect(page().querySelectorAll("button")).toHaveLength(1);
  expect(page().querySelector(".zepp-steps, .task-search, #account-zepp")).toBeNull();
  await click("添加账号");
  expect(host.querySelectorAll(".account-add-platforms button")).toHaveLength(7);
  expect(host.querySelectorAll(".account-add-choice")).toHaveLength(2);
  await press(host.querySelector(".account-add-choice"), "Zepp Life");
  expect(host.querySelectorAll(".zepp-check")).toHaveLength(2);
  await click("返回账号类型");
  expect(host.querySelector(".zepp-steps")).toBeNull();
});

it("取消添加时保留筛选，保存新账号后能直接看到它", async () => {
  backend.config = config({ tasks: [checkin], site_connections: [expired] });
  await mount();
  await click("账号");
  await click("只看异常");
  await type(search(), "AgentRouter");
  await click("添加账号");
  await press(host.querySelector('.account-add-dialog [aria-label="关闭"]'), "关闭");
  expect(search().value).toBe("AgentRouter");
  expect(page().querySelector(".account")).toBeNull();
  await click("添加账号");
  await press(host.querySelector(".account-add-choice"), "Zepp Life");
  await type(input("#account-add-user"), "13900001111");
  await type(input("#account-add-password"), "test-password");
  await click("保存账号");
  expect(search().value).toBe("");
  expect(page().textContent).toContain("139***1111");
});

it("只有网站授权时不出现刷步空态，可直接为未使用的授权创建任务", async () => {
  backend.config = config({ accounts: [], tasks: [], site_connections: [connection] });
  await mount();
  await click("账号");
  expect(page().querySelector(".empty, #account-zepp")).toBeNull();
  await click("创建签到任务");
  expect(calls("add_checkin_task")).toHaveLength(1);
});

it("临期的签到账号排在正常网站授权之前，可在列表直接更新授权", async () => {
  const daily = { ...zepp, id: "wb", name: "工作账号", kind: "daily-checkin" as const, site: "workbuddy" as const };
  backend.config = config({ accounts: [], tasks: [checkin, daily], site_connections: [connection] });
  const expiry = vi.spyOn(api, "workbuddyLoginState").mockResolvedValue({ days_left: 0, receipt_account_key: null });
  try {
    await mount();
    await click("账号");
    const rows = page().querySelectorAll(".account-row");
    expect(rows[0].textContent).toContain("工作账号");
    expect(rows[1].textContent).toContain(connection.account_label);
    await press(rows[0].querySelector(".btn-primary"), "更新授权");
    expect(host.querySelector('select option[value="wb"]:checked')).not.toBeNull();
  } finally { expiry.mockRestore(); }
});

it("统计与历史从页头展开，保留已移除账号的执行记录", async () => {
  backend.config = config({ accounts: [], tasks: [] });
  backend.logs = [{ id: "past", time: "2026-12-01 09:00:00", task_id: "old", task_name: "旧计划",
    trigger: "定时", success: 1, failed: 0, results: [], checkin: signed }];
  await mount();
  await click("账号");
  const history = page().querySelector<HTMLButtonElement>('.page-head [aria-controls="account-history"]')!;
  expect(history.getAttribute("aria-expanded")).toBe("false");
  await press(history, "统计与历史");
  expect(page().querySelector("#account-history:not([hidden])")?.textContent).toContain("旧计划");
  await type(search(), "找不到的账号");
  expect(page().querySelector('#account-history [role="status"]')?.textContent).toContain("没有匹配的账号资产");
  await press(page().querySelector('[aria-label="清除搜索"]'), "清除搜索");
  expect(search().value).toBe("");
  await press(history, "收起统计");
  expect(history.getAttribute("aria-expanded")).toBe("false");
});

it("编辑密码时收起移除操作，输入法确认不会提交，编辑区内 Esc 取消并回焦", async () => {
  await mount();
  await click("账号");
  const row = page().querySelector(".account")!;
  await act(async () => row.querySelector("summary")!.click());
  await click("修改密码");
  expect(row.querySelector(".account-more")).toBeNull();
  const field = input(".inline-pwd");
  await type(field, "draft");
  await act(async () => { field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", isComposing: true, bubbles: true })); });
  expect(calls("set_password")).toHaveLength(0);
  const toggle = row.querySelector<HTMLButtonElement>(".password-toggle")!;
  await act(async () => {
    toggle.focus();
    toggle.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(row.querySelector(".account-password-editor, details[open]")).toBeNull();
  expect(document.activeElement).toBe(row.querySelector(".account-password button"));
  await click("修改密码");
  expect(input(".inline-pwd").value).toBe("");
});

it("密码保存失败在原地保留草稿并提供重试，成功后恢复操作", async () => {
  let fail = true;
  mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
    if (fail && name === "set_password") throw "磁盘只读";
    return answer(name, args);
  });
  await mount();
  await click("账号");
  await click("修改密码");
  await type(input(".inline-pwd"), "draft");
  await click("保存密码");
  expect(page().querySelector('.account-password-editor [role="alert"]')?.textContent).toContain("重试");
  expect(input(".inline-pwd").value).toBe("draft");
  fail = false;
  await click("保存密码");
  expect(page().querySelector(".account-password-editor")).toBeNull();
  expect(page().querySelector(".account-more")).not.toBeNull();
  expect(calls("set_password")).toHaveLength(2);
});

it("更多操作可按 Esc 关闭，移除前显示关联任务影响并拦截连点", async () => {
  backend.config = config({ tasks: [zepp, checkin], site_connections: [connection] });
  await mount();
  await click("账号");
  const more = page().querySelector<HTMLDetailsElement>(".account .account-more")!;
  const toggle = more.querySelector("summary")!;
  expect(more.open).toBe(false);
  await act(async () => toggle.click());
  expect(more.open).toBe(true);
  await act(async () => { toggle.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
  expect(more.open).toBe(false);
  await act(async () => toggle.click());
  vi.useFakeTimers();
  await press(more.querySelector("button"), "移除账号");
  expect(page().querySelector('[role="alert"]')?.textContent).toContain("影响 1 项刷步任务");
  expect(page().querySelector(".account-password button")).toBeNull();
  expect(page().textContent).not.toContain(account.user);
  await click("确认移除");
  expect(calls("remove_account")).toHaveLength(0);
  const unbind = page().querySelector<HTMLDetailsElement>(".site-account .account-more")!;
  await act(async () => unbind.querySelector("summary")!.click());
  await press(unbind.querySelector("button"), "解绑");
  expect(page().textContent).toContain("1 项关联任务会保留");
  expect(calls("unbind_site_account")).toHaveLength(0);
  await act(async () => { vi.advanceTimersByTime(700); });
  await click("确认解除授权");
  expect(argsOf("unbind_site_account")).toEqual({ connection: connection.id });
  expect(calls("remove_account")).toHaveLength(0);
});
