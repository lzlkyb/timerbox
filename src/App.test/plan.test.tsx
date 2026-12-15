import { act } from "react";
import { expect, it } from "vitest";
import { answer, argsOf, backend, calls, checkin, click, cloudState, config, connection, host, input, mocks, mount, press, root, setupAppTest, type, zepp } from "./harness";
import { useCloud, type CloudCtl } from "../App/useCloud";
import { cloudProgress, snapshots } from "../planState";

setupAppTest();

it("时间轴合并相邻计划，选择同名任务只展开对应回执，保留任务编辑", async () => {
  const daily = { ...zepp, schedule: { ...zepp.schedule, weekdays: [0,1,2,3,4,5,6] } };
  backend.config = config({ tasks: [daily, { ...daily, id: "other" }, { ...daily, id: "paused", enabled: false }] });
  await mount();
  expect(host.querySelectorAll(".day-slot")).toHaveLength(1);
  expect(host.querySelector(".day-slot")?.textContent).toBe("2");
  await press(host.querySelector(".day-slot"), "查看同一时点的任务");
  await press(host.querySelectorAll<HTMLButtonElement>(".agenda-row button")[1], "查看第二项");
  expect(host.querySelector('.task-result[aria-expanded="true"]')?.closest(".task")?.getAttribute("data-task-id")).toBe("other");
  expect(host.querySelectorAll(".task-receipt")).toHaveLength(1);
  await click("查看任务详情");
  expect(input(".drawer-name").value).toBe(zepp.name);
  await press(host.querySelector(".drawer-title button"), "关闭");
  await press(host.querySelector(".task-receipt .icon-btn"), "收起回执");
  expect(host.querySelector(".task-receipt")).toBeNull();
  expect(calls("run_now")).toHaveLength(0);
});

it("单一时点能定位被搜索隐藏的任务，修改筛选后收起回执", async () => {
  backend.config = config({ tasks: [{ ...zepp, schedule: { ...zepp.schedule, weekdays: [0,1,2,3,4,5,6] } }] });
  await mount();
  const search = input(".task-search input");
  await type(search, "没有这个账号");
  await press(host.querySelector(".day-slot"), "打开计划");
  expect(search.value).toBe("");
  expect(host.querySelector(".task-receipt")?.textContent).toContain("尚无记录");
  await type(search, "没有这个账号");
  expect(host.querySelector(".task-receipt")).toBeNull();
});

it("按账号和待处理筛选，改名中保留面板，离线也能预览并仅执行确认过的本机任务", async () => {
  backend.config = config({ tasks: [zepp, checkin], site_connections: [connection] });
  mocks.invoke.mockImplementation((name, args) => name === "preview_run_now" ? Promise.resolve([checkin.id]) : answer(name, args));
  await mount();
  const search = input(".task-search input");
  await type(search, "wxyz");
  expect(host.querySelector(".task-name")?.textContent).toBe(checkin.name);
  await type(search, zepp.name);
  await click("待处理");
  await press(host.querySelector(".task-name"), "编辑缺少账号的任务");
  await type(input(".drawer-name"), "更新后的计划");
  expect(input(".drawer-name").value).toBe("更新后的计划");
  await press(host.querySelector(".drawer-title button"), "关闭");
  expect(host.querySelector(".task-name")).toBeNull();
  await click("执行本机任务");
  expect(host.querySelector("dialog")?.textContent).toContain(checkin.name);
  expect(calls("run_now")).toHaveLength(0);
  await click("确认执行 1 项");
  expect(argsOf("run_now")).toEqual({ taskIds: [checkin.id] });
  expect(calls("get_app_cloud_dashboard")).toHaveLength(0);
});

const email = "a@example.com";
const remote = { local_id: zepp.id, name: "异机计划", kind: zepp.kind, enabled: true, executor: "cloud" as const,
  schedule: null, device_name: "电脑二", device_id: 2, updated_at: 1, next_run_at: 1999999999 };
const dashboard = { email, is_admin: false, devices: [], jobs: [], runs: [], tasks: [remote] };

it("较晚的完成回执不覆盖另一个时点的排队和重试状态", () => {
  const job = { id: "a", device_id: 2, task_local_id: zepp.id, kind: zepp.kind, business_day: "2026-12-15",
    trigger: "定时", detail: "等待", status: "queued", attempts: 1, run_at: 1999999999, updated_at: 2 };
  const data = snapshots({ ...dashboard, jobs: [job, { ...job, id: "b", status: "done", updated_at: 3 }] });
  expect(cloudProgress(data.get("2:" + zepp.id))).toMatchObject({ busy: true, retry: expect.stringContaining("重试") });
});

it("离线保留快照，乱序响应、切换账号和退出后的回执不能还原旧任务", async () => {
  backend.cloud = cloudState({ logged_in: true, account_email: email, device_id: 1 });
  const pending: Array<(value: unknown) => void> = [];
  mocks.invoke.mockImplementation((name, args) => name === "get_app_cloud_dashboard"
    ? new Promise(resolve => pending.push(resolve)) : answer(name, args));
  let cloud!: CloudCtl;
  function Probe() { cloud = useCloud(); return null; }
  await act(async () => { root.render(<Probe />); });
  await act(async () => { void cloud.refreshDashboard(); });
  await act(async () => { pending[1](dashboard); pending[0]({ ...dashboard, tasks: [] }); });
  expect(cloud.dashboard?.tasks).toHaveLength(1);
  mocks.invoke.mockRejectedValueOnce("断网");
  await act(async () => { await cloud.refreshDashboard(); });
  expect(cloud.dashboardError).toContain("断网");
  expect(cloud.dashboard?.tasks).toHaveLength(1);
  const refreshAfterRun = cloud.refreshDashboard;
  backend.cloud = cloudState({ logged_in: true, account_email: "b@example.com", device_id: 1 });
  await act(async () => { cloud.reload(); });
  expect(cloud.dashboard).toBeNull();
  await act(async () => { pending[2](dashboard); });
  expect(cloud.dashboard).toBeNull();
  await act(async () => { void refreshAfterRun(); });
  await act(async () => { pending[3]({ ...dashboard, email: "b@example.com" }); });
  expect(cloud.dashboard?.email).toBe("b@example.com");
  expect(cloud.dashboardError).toBe("");
  await act(async () => { void cloud.refreshDashboard(); });
  await act(async () => { await cloud.logout(); });
  await act(async () => { pending[4]({ ...dashboard, email: "b@example.com" }); });
  expect(cloud.dashboard).toBeNull();
});
