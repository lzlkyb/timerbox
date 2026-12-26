import { act } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { saveLocalPreferences } from "../agent/localPreferences";
import { dispatch, getPet } from "../agent/petStore";
import { answer, calls, click, host, input, mocks, mount, press, selectSoftware, setupAppTest, type } from "./harness";

setupAppTest();
beforeEach(() => { vi.useFakeTimers(); });

const art = () => host.querySelector<HTMLElement>(".ed-pet .yue-art")!;
const sheet = () => art().dataset.sheet;
const advance = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });

async function edit() {
  await mount();
  await press(host.querySelector(".expand-task"), "编辑任务");
}

it("新建从好奇到等待，时间有效后只指引一次，取消不报成功", async () => {
  await mount();
  await click("新建任务");
  await selectSoftware("zepp-step");
  expect(sheet()).toBe("tilt");
  advance(4500);
  expect(sheet()).toBe("wait-confirm");
  await click("批量编辑");
  const times = input(".create-time textarea");
  await type(times, "25:00");
  expect(sheet()).toBe("think-read");
  await type(times, "08:00");
  advance(300);
  expect(sheet()).toBe("think-read");
  await type(times, "08:0");
  advance(500);
  expect(sheet()).toBe("think-read");
  await type(times, "08:10");
  advance(1000);
  expect(sheet()).toBe("point-guide");
  expect(getPet().flash).toBeNull();
  advance(4500);
  await type(times, "08:1");
  await type(times, "08:12");
  advance(1000);
  expect(sheet()).toBe("wait-confirm");
  await click("取消");
  await click("放弃创建");
  expect(getPet().successCount).toBe(0);
});

it("选择提醒模板不算填写，提交未返回或失败时不庆祝", async () => {
  let fail!: () => void;
  mocks.invoke.mockImplementation((name, args) => name === "add_manual_checkin"
    ? new Promise((_, reject) => { fail = () => reject("创建失败"); }) : answer(name, args));
  await mount();
  await click("新建任务");
  await selectSoftware("manual-checkin");
  expect(sheet()).toBe("tilt");
  advance(1000);
  expect(sheet()).toBe("tilt");
  await click("创建提醒");
  expect(sheet()).toBe("working-loop");
  expect(getPet().successCount).toBe(0);
  await act(async () => { fail(); });
  expect(sheet()).toBe("concerned");
  expect(getPet().successCount).toBe(0);
});

it("授权必填项未补齐时不鼓励，业务抢占后不补播", async () => {
  await mount();
  await click("新建任务");
  await selectSoftware("daily-checkin", "agentrouter-claim");
  await type(input('[name="alias"]'), "主号");
  await type(input('[name="login"]'), "example");
  advance(1000);
  expect(sheet()).toBe("think-read");
  await type(input('[name="password"]'), "example");
  advance(1000);
  expect(sheet()).toBe("point-guide");
  act(() => dispatch({ type: "enter", state: "executing", now: Date.now() }));
  expect(sheet()).toBe("working-loop");
  act(() => dispatch({ type: "leave", state: "executing", now: Date.now() }));
  expect(sheet()).toBe("wait-confirm");
  await type(input('[name="login"]'), "");
  expect(sheet()).toBe("think-read");
});

it("编辑观察草稿，校验、恢复与保存中都不庆祝，写入确认后只反馈一次", async () => {
  let finish!: () => void;
  mocks.invoke.mockImplementation((name, args) => name === "save_config"
    ? new Promise<void>(resolve => { finish = resolve; }) : answer(name, args));
  await edit();
  expect(sheet()).toBe("listen");
  await type(input(".drawer-name"), " ");
  expect(sheet()).toBe("think-read");
  await click("保存修改");
  expect(calls("save_config")).toHaveLength(0);
  await click("恢复原设置");
  expect(sheet()).toBe("listen");
  await type(input(".drawer-name"), "新计划");
  expect(sheet()).toBe("wait-confirm");
  await click("保存修改");
  expect(sheet()).toBe("working-loop");
  expect(getPet().successCount).toBe(0);
  await act(async () => { finish(); });
  expect(sheet()).toBe("celebrate");
  expect(getPet().successCount).toBe(1);
  advance(4500);
  expect(sheet()).toBe("listen");
  await type(input(".drawer-name"), "再次修改");
  await click("保存修改");
  await act(async () => { finish(); });
  expect(sheet()).toBe("listen");
});

it("保存失败保留草稿，不触发成功", async () => {
  mocks.invoke.mockImplementation((name, args) => name === "save_config" ? Promise.reject("写入失败") : answer(name, args));
  await edit();
  await type(input(".drawer-name"), "草稿");
  await click("保存修改");
  expect(input(".drawer-name").value).toBe("草稿");
  expect(getPet().successCount).toBe(0);
  expect(sheet()).toBe("concerned");
});

it("步数和时间错误仍在思考，改正并保存关闭后只发一次反馈", async () => {
  await edit();
  const min = input('.create-targets [aria-label="最少步数"]');
  await type(min, "300");
  expect(sheet()).toBe("think-read");
  await type(min, "150");
  await click("批量编辑");
  await type(input(".create-time textarea"), "08:");
  expect(sheet()).toBe("think-read");
  await type(input(".create-time textarea"), "08:45");
  expect(sheet()).toBe("wait-confirm");
  await click("取消");
  await click("保存并关闭");
  expect(art()).toBeNull();
  expect(getPet().flash?.clip).toBe("success");
  expect(getPet().successCount).toBe(1);
});

it.each(["quiet", "executing"])("%s 时保存并关闭不抢占、不补播", async mode => {
  if (mode === "quiet") saveLocalPreferences({ companionMode: "quiet" });
  await edit();
  if (mode === "executing") act(() => dispatch({ type: "enter", state: "executing", now: Date.now() }));
  await type(input(".drawer-name"), "新计划");
  expect(sheet()).toBe(mode === "quiet" ? "idle-loop" : "working-loop");
  await click("取消");
  await click("保存并关闭");
  expect(calls("save_config")).toHaveLength(1);
  expect(getPet().successCount).toBe(0);
  expect(getPet().flash).toBeNull();
});
