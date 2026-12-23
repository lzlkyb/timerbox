import { act } from "react";
import { expect, it, vi } from "vitest";
import { answer, argsOf, click, host, input, mocks, mount, press, setupAppTest, type } from "./harness";

setupAppTest();

function hit(selector: string) {
  return press(host.querySelector<HTMLButtonElement>(selector), selector);
}

it("折叠偏好和窄窗自动收起互不覆盖，搜索可临时展开目录", async () => {
  const initial = window.innerWidth;
  const resize = (width: number) => act(async () => {
    Object.defineProperty(window, "innerWidth", { value: width, configurable: true });
    window.dispatchEvent(new Event("resize"));
  });
  try {
    localStorage.setItem("timerbox.sidebarCollapsed", "true");
    await mount();
    expect(host.querySelector(".sidebar-collapse")?.getAttribute("aria-expanded")).toBe("false");
    await hit(".sidebar-collapse");
    expect(localStorage.getItem("timerbox.sidebarCollapsed")).toBe("false");
    await resize(720);
    await click("设置");
    await hit(".settings-search-collapsed");
    expect(input(".settings-search input")).toBeTruthy();
    await hit(".sidebar-collapse");
    await resize(initial);
    expect(host.querySelector(".sidebar-collapse")?.getAttribute("aria-expanded")).toBe("true");
  } finally { await resize(initial); }
});

it("设置替换工作区导航，搜索展开配对表单，返回时保留原页面", async () => {
  await mount();
  expect(host.querySelectorAll(".update-badge")).toHaveLength(1);
  expect(host.querySelector(".sidebar-settings-link + .update-badge")).not.toBeNull();
  await click("账号");
  await click("设置");
  expect(host.querySelector(".sidebar-nav")).toBeNull();
  const search = input(".settings-search input");
  await type(search, "不存在的选项");
  expect(host.querySelector(".settings-search-empty")).not.toBeNull();
  await type(search, "服务器");
  await hit(".settings-search-result");
  expect(document.activeElement).toBe(input("#cloud-origin"));
  expect(input("#cloud-origin").closest("details")?.open).toBe(true);
  expect(input("#cloud-origin").closest("[hidden]")).toBeNull();
  expect(input("#account-gap").closest("[hidden]")).not.toBeNull();
  await click("返回工作区");
  expect(host.querySelector(".sidebar-nav [aria-current=page]")?.textContent).toBe("账号");
});

it("回车优先命中具体设置项，不被同组分类简介抢占", async () => {
  await mount();
  await click("设置");
  const search = input(".settings-search input");
  for (const [query, selector] of [
    ["主题", ".settings-theme-options [aria-pressed=true]"], ["配对", "#cloud-code"],
    ["预下载", "#update-preload"], ["密钥", "#ai-key"], ["超时", "#ai-timeout"],
  ]) {
    await type(search, query);
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    await act(async () => { search.dispatchEvent(enter); });
    expect(enter.defaultPrevented).toBe(true);
    expect(document.activeElement, query).toBe(host.querySelector(selector));
    expect(document.activeElement?.closest("[data-located]")).not.toBeNull();
  }
});

it("搜索等待玥玥配置加载，切换分类不会丢失未提交输入", async () => {
  await mount();
  await click("设置");
  await type(input(".settings-search input"), "免打扰");
  await hit(".settings-search-result");
  expect(document.activeElement?.getAttribute("aria-label")).toBe("开启免打扰");
  await type(input("#ai-key"), "unsaved");
  await hit(".settings-search button");
  await click("任务执行");
  expect(input("#account-gap").closest("[hidden]")).toBeNull();
  expect(host.querySelector("[data-located]")).toBeNull();
  await click("盒仔玥玥");
  expect(input("#ai-key").value).toBe("unsaved");
});

it("任务通知默认开启，保存失败保持原值，重试落盘", async () => {
  let fail = true;
  mocks.invoke.mockImplementation((name, args) => name === "save_config" && fail ? Promise.reject("磁盘不可写") : answer(name, args));
  await mount();
  await click("设置");
  const toggle = input("#task-notifications");
  expect(toggle.checked).toBe(true);
  await act(async () => toggle.click());
  expect(toggle.checked).toBe(true);
  expect(host.querySelector(".toast-error")?.textContent).toContain("磁盘不可写");
  fail = false;
  await act(async () => toggle.click());
  expect(toggle.checked).toBe(false);
  expect(argsOf("save_config", 1).cfg).toMatchObject({ task_notifications: false });
});

it("macOS 三色灯的缩放和独立全屏走不同窗口动作", async () => {
  const ua = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Macintosh)");
  try {
    await mount();
    expect(host.querySelectorAll(".mac-traffic button")).toHaveLength(3);
    await hit(".traffic-zoom");
    await hit(".traffic-minimize");
    await hit(".window-controls > .win-btn");
    expect(argsOf("mac_main_window_action", 0)).toEqual({ action: "toggle-maximize" });
    expect(argsOf("mac_main_window_action", 1)).toEqual({ action: "minimize" });
    expect(argsOf("mac_main_window_action", 2)).toEqual({ action: "toggle-fullscreen" });
  } finally { ua.mockRestore(); }
});
