import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { button, calls, click, host, input, mount, press, selectSoftware, setupAppTest, type } from "../App.test/harness";
import * as motion from "../motion";

setupAppTest();
afterEach(() => { vi.restoreAllMocks(); });

it("目录、配置、子页与预览按进退方向切换，不替换表单或预览", async () => {
  await mount();
  await click("新建任务");
  const animate = vi.spyOn(motion, "animateUI");
  await selectSoftware("zepp-step");
  const body = host.querySelector(".ed-body");
  const preview = host.querySelector(".ed-preview");
  const field = input('[aria-label="时点 1 小时"]');
  function direction(target: Element | null, forward: boolean) {
    expect(animate).toHaveBeenCalledWith(target, [expect.objectContaining({ translate: forward ? "12px 0" : "-12px 0" }), expect.anything()]);
    animate.mockClear();
  }
  direction(body, true);
  await click("更多设置");
  direction(body, true);
  await click("返回任务");
  direction(body, false);
  await press(host.querySelector(".ed-strip"), "执行预览");
  direction(preview, true);
  await press(host.querySelector(".ed-strip"), "返回编辑");
  direction(body, false);
  expect(input('[aria-label="时点 1 小时"]')).toBe(field);
  expect(host.querySelector(".ed-preview")).toBe(preview);
  await press(host.querySelector('header [aria-label="返回"]'), "返回目录");
  direction(host.querySelector(".ed-catalog"), false);
});

it("新建时可从预览通过禁用原因定位无效时间，不丢弃草稿", async () => {
  await mount();
  await click("新建任务");
  await selectSoftware("zepp-step");
  const field = input('[aria-label="时点 2 分钟"]');
  await type(field, "");
  await press(host.querySelector(".ed-strip"), "预览");
  await press(host.querySelector(".create-block-reason button"), "定位时间");
  expect(document.activeElement).toBe(field);
  expect(field.value).toBe("");
  expect(button("创建任务")?.disabled).toBe(true);
  await type(field, "25");
  expect(button("创建任务")?.disabled).toBe(false);
});

it("跨午夜插入和删除时点保留排序与焦点，减少动画仍能连续操作", async () => {
  await mount();
  await click("新建任务");
  await selectSoftware("zepp-step");
  const list = host.querySelector<HTMLElement>(".ed-times")!;
  const animate = vi.spyOn(motion, "animateUI");
  const add = list.querySelector<HTMLButtonElement>(".ed-add")!;
  const times = () => Array.from(list.querySelectorAll(".time-chip-x"), el => el.getAttribute("aria-label"));
  const original = times();
  await press(add, "添加时点");
  expect(times()).toEqual(["删除 01:49", ...original]);
  expect(animate).toHaveBeenCalledWith(list.firstElementChild, [expect.objectContaining({ scale: .94 }), {}]);
  await press(list.querySelector(".time-chip-x"), "移除跨日时点");
  expect(times()).toEqual(original);
  expect(document.activeElement).toBe(list.querySelector("input"));
  vi.spyOn(motion, "motionAllowed").mockReturnValue(false);
  animate.mockClear();
  await press(add, "再次添加时点");
  expect(times()).toEqual(["删除 01:49", ...original]);
  expect(animate.mock.calls.some(([el]) => el && list.contains(el))).toBe(false);
});

it("编辑步数在原预览显示目标值，错误保存返回编辑定位字段，纠正后才显示成功", async () => {
  await mount();
  await press(host.querySelector(".expand-task"), "编辑任务");
  const details = host.querySelector(".ed-details");
  const animate = vi.spyOn(motion, "animateUI");
  const field = input('.create-targets [aria-label="最少步数"]');
  await type(field, "120");
  expect(details?.textContent).toContain("120–200 步");
  expect(animate).toHaveBeenCalledWith(details, expect.any(Array), 320);
  await type(field, "350");
  await press(host.querySelector(".ed-strip"), "预览");
  await click("保存修改");
  expect(document.activeElement).toBe(field);
  expect(host.querySelector(".ed-layout.see")).toBeNull();
  expect(host.querySelector(".task-save-error")?.textContent).toContain("最小值不能大于最大值");
  expect(calls("save_config")).toHaveLength(0);
  await type(field, "150");
  await click("保存修改");
  expect(host.querySelector(".task-save-status.is-saved svg")).not.toBeNull();
  expect(calls("save_config")).toHaveLength(1);
});

it.each(["关闭", "放弃修改", "保存并关闭"])("编辑任务：%s 等待弹窗退场后再卸载", async (action) => {
  await mount();
  await press(host.querySelector(".expand-task"), "编辑任务");
  const box = host.querySelector<HTMLElement>(".ed-dialog .ed-box")!;
  let finish!: () => void;
  box.animate = vi.fn(() => ({ finished: new Promise<void>(resolve => { finish = resolve; }) } as unknown as Animation));
  if (action !== "关闭") await type(input(".drawer-name"), "新名称");
  await press(host.querySelector(".drawer-title button"), "关闭");
  if (action !== "关闭") {
    expect(box.animate).not.toHaveBeenCalled();
    await click(action);
  }
  expect(box.hasAttribute("data-exiting")).toBe(true);
  expect(box.isConnected).toBe(true);
  expect(calls("save_config")).toHaveLength(action === "保存并关闭" ? 1 : 0);
  await act(async () => finish());
  expect(box.isConnected).toBe(false);
  expect(!!host.querySelector(".task[data-editor-saved]")).toBe(action === "保存并关闭");
});
