import { act } from "react";
import { expect, it, vi } from "vitest";
import {
  account, answer, argsOf, backend, calls, checkin, click, config, connection, host, input, mocks, mount,
  press, setupAppTest, signed, type, zepp,
} from "./harness";
import { api } from "../api";

setupAppTest();

const page = () => host.querySelector<HTMLElement>("#view-accounts")!;
const search = () => input('#view-accounts input[type="search"]');
const expired = { ...connection, auth_state: "needs-auth" as const };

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
  const expiry = vi.spyOn(api, "workbuddyLoginState").mockResolvedValue(0);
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
