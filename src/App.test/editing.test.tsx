import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import {
  answer,
  backend,
  button,
  calls,
  config,
  emit,
  host,
  input,
  mount,
  mocks,
  press,
  settle,
  setupAppTest,
  signed,
  status,
  type,
  zepp,
  checkin,
  click,
} from "./harness";

setupAppTest();

describe("后台重新读配置时不抹掉没提交的输入", () => {
  it("任务名敲到一半时一次签到跑完：名字还在，后端那边的改动也跟上", async () => {
    backend.config = config({ tasks: [zepp, checkin] });
    await mount();
    await press(host.querySelector(".task-name"), "任务详情");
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
    expect(input('input[aria-label="启用任务 刷步"]').checked).toBe(false);
  });

  it("密码敲到一半时后台重读配置：输入框不会被清空", async () => {
    // 密码不下发：后端读回来的永远是空串
    backend.config = config({
      accounts: [{ id: "acc-1", user: "+8613800138000", password: "", enabled: true }],
      tasks: [zepp, checkin],
    });
    await mount();
    await click("账号");
    await click("修改密码");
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

    expect(host.querySelector(".task-name")?.textContent).toBe("后端改的名字");
  });

  it("连续刷新时较旧的配置响应不会覆盖较新的结果", async () => {
    backend.config = config({ tasks: [zepp] });
    await mount();

    const onRunComplete = mocks.handlers.get("run-complete");
    expect(onRunComplete).toBeDefined();
    const pending: Array<(value: unknown) => void> = [];
    mocks.invoke.mockImplementation((name, args) => name === "get_config"
      ? new Promise(resolve => pending.push(resolve))
      : answer(name, args));
    const event = {
      task_id: checkin.id,
      task_name: checkin.name,
      trigger: "定时",
      success: 1,
      failed: 0,
      results: [],
      checkin: signed,
    };

    await act(async () => {
      onRunComplete!({ payload: event });
      onRunComplete!({ payload: event });
    });
    expect(pending).toHaveLength(2);

    pending[1](config({ tasks: [{ ...zepp, name: "较新的配置" }] }));
    pending[0](config({ tasks: [{ ...zepp, name: "迟到的旧配置" }] }));
    await settle();

    expect(host.querySelector(".task-name")?.textContent).toBe("较新的配置");
  });
});

describe("删除任务要两段确认", () => {
  it("连点两下不会真的删掉：第二下落在「确认删除」上，但不算确认", async () => {
    await mount();
    await press(host.querySelector(".expand-task"), "任务详情");
    expect(host.querySelector('.ed-menu')).toBeNull();
    await press(host.querySelector(".ed-options button"), "更多操作");
    expect(host.querySelector('.ed-menu')).not.toBeNull();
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

describe("正在执行", () => {
  it("主窗口在任务跑到一半时重建：没收到开始事件，也显示执行中", async () => {
    backend.status = status({
      running: { task_id: "zepp-step", task_name: "刷步", kind: "zepp-step" },
    });
    await mount();

    expect(button("执行中…")?.disabled).toBe(true);
  });
});
