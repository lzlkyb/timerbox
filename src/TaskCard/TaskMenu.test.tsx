import { act } from "react";
import { expect, it, vi } from "vitest";
import { argsOf, backend, calls, host, mount, press, setupAppTest, status, zepp } from "../App.test/harness";

setupAppTest();

const trigger = () => host.querySelector<HTMLButtonElement>(".task-menu-trigger")!;
const menu = () => document.querySelector<HTMLElement>(".task-row-menu");
const item = (label: string) => [...menu()!.querySelectorAll("button")].find(b => b.textContent === label);
const choose = (label: string) => press(item(label), label);
const open = () => press(trigger(), "更多操作");

async function key(key: string, target = document.activeElement) {
  await act(async () => { target!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
}

it("省略号仅弹出菜单，键盘可从两端打开、循环选择并返回原按钮", async () => {
  await mount();
  await open();
  expect(host.querySelector("dialog")).toBeNull();
  expect(trigger().getAttribute("aria-controls")).toBe(menu()?.id);
  expect(document.activeElement).toBe(item("编辑任务"));
  await key("ArrowUp");
  expect(document.activeElement).toBe(item("删除任务"));
  await key("Home");
  await key("ArrowDown");
  expect(document.activeElement).toBe(item("暂停任务"));
  await key("Escape");
  expect(menu()).toBeNull();
  expect(document.activeElement).toBe(trigger());
  await key("ArrowUp");
  expect(document.activeElement).toBe(item("删除任务"));
  await key("Tab");
  expect(menu()).toBeNull();
  expect(calls("remove_task")).toHaveLength(0);
});

it("菜单在滚动容器外定位，贴底时向上展开，滚动和外部点击可收起", async () => {
  await mount();
  const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(164);
  try {
    trigger().getBoundingClientRect = () => new DOMRect(480, window.innerHeight - 40, 32, 32);
    await open();
    expect(menu()?.parentElement).toBe(document.body);
    expect(Number.parseInt(menu()!.style.top) + 164).toBeLessThan(window.innerHeight - 40);
    await act(async () => { host.dispatchEvent(new Event("scroll")); });
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(trigger());
    await open();
    await act(async () => { host.dispatchEvent(new Event("pointerdown", { bubbles: true })); });
    expect(menu()).toBeNull();
  } finally {
    height.mockRestore();
  }
});

it("暂停和恢复直接保存当前任务，保留计划，复制进入新建流程", async () => {
  await mount();
  await open();
  await choose("暂停任务");
  expect(menu()).toBeNull();
  expect(host.querySelector("dialog")).toBeNull();
  expect(argsOf("save_config").cfg).toMatchObject({ tasks: [{ ...zepp, enabled: false }] });
  await open();
  await choose("启用任务");
  expect(backend.config.tasks[0].enabled).toBe(true);
  await open();
  await choose("复制任务");
  expect(host.querySelector(".ed-identity")?.textContent).toContain("复制任务");
  expect(host.querySelector(".plan-drawer")).toBeNull();
  expect(menu()).toBeNull();
});

it("明确点编辑才进入编辑，编辑器内仍保留更多操作", async () => {
  await mount();
  await open();
  await choose("编辑任务");
  expect(menu()).toBeNull();
  expect(host.querySelector(".plan-drawer .drawer-name")).not.toBeNull();
  expect(host.querySelector(".ed-menu")).toBeNull();
  await press(host.querySelector(".ed-options button"), "编辑器内的更多操作");
  expect(host.querySelector(".ed-menu")?.textContent).toContain("删除任务");
});

it("执行中允许查看编辑器，但不能从菜单修改、复制或删除", async () => {
  backend.status = status({ running: { task_id: zepp.id, task_name: zepp.name, kind: zepp.kind } });
  await mount();
  await open();
  for (const label of ["暂停任务", "复制任务", "删除任务"]) expect(item(label)?.disabled).toBe(true);
  await key("End");
  expect(document.activeElement).toBe(item("编辑任务"));
});

it("行尾和编辑器之间不会传递删除确认，编辑器仍拦截双击", async () => {
  await mount();
  vi.useFakeTimers();
  await open();
  await choose("删除任务");
  await choose("编辑任务");
  await act(async () => { vi.advanceTimersByTime(700); });
  await press(host.querySelector(".ed-options button"), "更多操作");
  await press(host.querySelector('.ed-menu button[title="删除任务"]'), "删除任务");
  const confirm = host.querySelector<HTMLButtonElement>('.ed-menu button[title="确认删除任务"]');
  await press(confirm, "确认删除");
  expect(calls("remove_task")).toHaveLength(0);
  await act(async () => { vi.advanceTimersByTime(700); });
  await press(confirm, "确认删除");
  expect(calls("remove_task")).toHaveLength(1);
});

it("删除拦截连点，退出再打开时不复用上次的确认", async () => {
  await mount();
  vi.useFakeTimers();
  await open();
  await choose("删除任务");
  await choose("确认删除");
  expect(calls("remove_task")).toHaveLength(0);
  await key("Escape");
  await act(async () => { vi.advanceTimersByTime(700); });
  await open();
  await choose("删除任务");
  expect(calls("remove_task")).toHaveLength(0);
  await act(async () => { vi.advanceTimersByTime(700); });
  await choose("确认删除");
  expect(calls("remove_task")).toHaveLength(1);
  expect(menu()).toBeNull();
});
