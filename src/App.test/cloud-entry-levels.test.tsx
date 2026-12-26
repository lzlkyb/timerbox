import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import type { CloudCtl } from "../App/useCloud";
import {
  backend, button, click, cloudState, config, host, mount, press, root, setupAppTest, settle,
} from "./harness";
// 先加载 harness，让云端组件使用测试环境提供的 Tauri 调用。
import CloudCenterView from "../App/views/CloudCenterView";

setupAppTest();

describe("云端入口与查看层级", () => {
  it("设置页默认收起连接配置，并把日常入口指向云端中心", async () => {
    await mount();
    await click("设置");
    await click("云端连接");
    await settle();

    const advanced = host.querySelector<HTMLDetailsElement>("#view-settings details.cloud-panel");
    expect(advanced?.open).toBe(false);
    expect(advanced?.querySelector("summary")?.textContent).toContain("服务器与配对");

    await press(button("打开云端中心"), "打开云端中心");
    expect(host.querySelector("#view-cloud")?.hasAttribute("hidden")).toBe(false);
  });

  it("概览只把已启用的云端任务统计为正在执行", async () => {
    backend.config = config({ tasks: [] });
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "a@example.com", device_id: 1 });
    backend.cloudDashboard = {
      email: "a@example.com",
      is_admin: false,
      tasks: [
        { local_id: "active", kind: "zepp-step", name: "启用任务", executor: "cloud", enabled: true, schedule: null, device_id: 1, device_name: "测试机", updated_at: 1 },
        { local_id: "paused", kind: "zepp-step", name: "暂停任务", executor: "cloud", enabled: false, schedule: null, device_id: 1, device_name: "测试机", updated_at: 1 },
      ],
      devices: [], runs: [], jobs: [],
    };

    const cloud = {
      cloud: backend.cloud,
      dashboard: backend.cloudDashboard,
      refreshing: false, busy: false, dashboardError: "", msg: null, origin: "", code: "",
      setOrigin: vi.fn(), setCode: vi.fn(), saveOrigin: vi.fn(), test: vi.fn(), pair: vi.fn(), unpair: vi.fn(),
      sync: vi.fn(), retryCreds: vi.fn(), login: vi.fn(), sendRegisterCode: vi.fn(), register: vi.fn(),
      sendResetCode: vi.fn(), resetPassword: vi.fn(), connectDevice: vi.fn(), logout: vi.fn(), reload: vi.fn(),
      refreshDashboard: vi.fn(), time: (ts: number) => String(ts),
    } as unknown as CloudCtl;
    await act(async () => {
      root.render(<CloudCenterView active cloud={cloud} onOpenMembership={vi.fn()} />);
    });
    await settle();
    const stat = host.querySelector<HTMLButtonElement>(".workspace-devices button");
    expect(stat?.textContent).toContain("已启用 1 项");
    expect(stat?.title).toContain("共同步 2 项");
  });

  it("执行记录是普通查看，作业是高级诊断，并提供统一日志回调", async () => {
    const onOpenLogs = vi.fn();
    const cloud = {
      cloud: cloudState({ logged_in: true, paired: true, account_email: "a@example.com", device_id: 1 }),
      dashboard: {
        email: "a@example.com", is_admin: false,
        tasks: [], devices: [], runs: [{
          id: "run-1", task_local_id: "task-1", outcome: "checked", detail: "完成", trigger: "manual", created_at: 1,
        }], jobs: [{
          id: "job-1", task_local_id: "task-1", kind: "zepp-step", business_day: "2026-12-16", status: "queued", detail: "排队中", trigger: "schedule", updated_at: 1,
        }],
      },
      refreshing: false, busy: false, dashboardError: "", msg: null, origin: "", code: "",
      setOrigin: vi.fn(), setCode: vi.fn(), saveOrigin: vi.fn(), test: vi.fn(), pair: vi.fn(), unpair: vi.fn(),
      sync: vi.fn(), retryCreds: vi.fn(), login: vi.fn(), sendRegisterCode: vi.fn(), register: vi.fn(),
      sendResetCode: vi.fn(), resetPassword: vi.fn(), connectDevice: vi.fn(), logout: vi.fn(), reload: vi.fn(),
      refreshDashboard: vi.fn(), time: (ts: number) => String(ts),
    } as unknown as CloudCtl;

    await act(async () => {
      root.render(<CloudCenterView active cloud={cloud} onOpenLogs={onOpenLogs} onOpenMembership={vi.fn()} />);
    });
    await settle();
    await press(host.querySelector<HTMLButtonElement>("#cloud-tab-runs"), "执行记录");
    expect(host.querySelector("#cloud-panel-runs")?.textContent).toContain("普通查看");
    await press(button("打开统一日志"), "打开统一日志");
    expect(onOpenLogs).toHaveBeenCalledTimes(1);
    await press(button("在统一日志中查找"), "在统一日志中查找");
    expect(onOpenLogs).toHaveBeenLastCalledWith(expect.objectContaining({ id: "run-1", task_local_id: "task-1" }));

    await press(host.querySelector<HTMLButtonElement>("#cloud-tab-jobs"), "云端作业");
    expect(host.querySelector("#cloud-panel-jobs")?.textContent).toContain("高级诊断");
  });
});
