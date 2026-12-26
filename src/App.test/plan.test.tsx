import { act } from "react";
import { expect, it, vi } from "vitest";
import { answer, argsOf, backend, calls, checkin, click, cloudState, config, connection, emit, host, input, mocks, mount, press, root, settle, setupAppTest, type, zepp } from "./harness";
import * as motion from "../motion";
import { getPet } from "../agent/petStore";
import { useCloud, type CloudCtl } from "../App/useCloud";
import { cloudProgress, snapshots } from "../planState";

setupAppTest();

it("长任务名在列表和下次执行中保留完整文本", async () => {
  const name = "工作日运动计划".repeat(12);
  backend.config = config({ tasks: [{ ...zepp, name }] });
  backend.status.tasks = [{ task_id: zepp.id, next_run: "明天 08:30", next_run_at: Date.now() / 1000 + 86400, has_retry: false }];
  await mount();
  await click("今日计划");
  for (const selector of [".task-name", ".next-info b"]) {
    const el = host.querySelector(selector);
    expect(el?.textContent).toBe(name);
    expect(el?.getAttribute("title")).toBe(name);
  }
});

it("编辑任务时只解码预览里的玥玥，关闭后恢复山谷舞台", async () => {
  backend.config = config({ tasks: [zepp] });
  await mount();
  expect(host.querySelector(".pet-stage video")).not.toBeNull();
  await press(host.querySelector(".expand-task"), "打开任务编辑");
  expect(host.querySelector(".ed-pet video")).not.toBeNull();
  expect(host.querySelectorAll(".yue-art video")).toHaveLength(1);
  await press(host.querySelector(".drawer-title button"), "关闭");
  expect(host.querySelector(".pet-stage video")).not.toBeNull();
  expect(host.querySelectorAll(".yue-art video")).toHaveLength(1);
});

it("时间轴合并相邻计划，选择同名任务只展开对应回执，保留任务编辑", async () => {
  const daily = { ...zepp, schedule: { ...zepp.schedule, weekdays: [0,1,2,3,4,5,6] } };
  backend.config = config({ tasks: [
    daily,
    { ...daily, id: "other", schedule: { ...daily.schedule, times: ["09:00"] } },
    { ...daily, id: "third", schedule: { ...daily.schedule, times: ["09:10"] } },
    { ...daily, id: "fourth", schedule: { ...daily.schedule, times: ["09:20"] } },
    { ...daily, id: "paused", enabled: false, schedule: { ...daily.schedule, times: ["10:30"] } },
  ] });
  await mount();
  expect(host.querySelectorAll(".day-slot")).toHaveLength(1);
  expect(host.querySelector(".day-plot")?.classList.contains("day-plot-brands")).toBe(true);
  expect(host.querySelectorAll(".day-slot-brand")).toHaveLength(1);
  expect(host.querySelector(".day-slot-more")?.textContent).toBe("+3");
  expect(host.querySelector(".day-slot-branded")?.getAttribute("aria-label")).toContain("08:30–09:20");
  await press(host.querySelector(".day-slot-branded"), "查看相近时点任务");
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
  expect(host.querySelector(".day-slot-branded .day-slot-brand")).not.toBeNull();
  await press(host.querySelector(".day-slot-branded"), "打开计划");
  expect(search.value).toBe("");
  expect(host.querySelector(".task-receipt")?.textContent).toContain("尚无记录");
  await type(search, "没有这个账号");
  expect(host.querySelector(".task-receipt")).toBeNull();
});

it("按账号和待处理筛选，改名中保留面板，离线也能预览并仅执行确认过的本机任务", async () => {
  backend.config = config({ accounts: [], tasks: [zepp, checkin], site_connections: [connection] });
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
  expect(host.textContent).toContain("尚有未保存的修改");
  await click("放弃修改");
  expect(host.querySelector(".plan-drawer")).toBeNull();
  await click("执行本机任务");
  expect(host.querySelector("dialog")?.textContent).toContain(checkin.name);
  expect(calls("run_now")).toHaveLength(0);
  await click("确认执行 1 项");
  expect(argsOf("run_now")).toEqual({ taskIds: [checkin.id] });
  expect(calls("get_app_cloud_dashboard")).toHaveLength(0);
});

it("任务草稿只在明确保存后写入，并显示已保存状态", async () => {
  backend.config = config({ tasks: [zepp] });
  await mount();
  await press(host.querySelector(".expand-task"), "打开任务编辑");
  await type(input(".drawer-name"), "改名草稿");
  expect(calls("save_config")).toHaveLength(0);
  await click("保存修改");
  expect(argsOf("save_config").cfg).toMatchObject({ tasks: [{ id: zepp.id, name: "改名草稿" }] });
  expect(host.querySelector(".task-save-status")?.textContent).toContain("已保存");
});

it("执行时点输入尚未点应用时也会纳入保存和退出提示", async () => {
  backend.config = config({ tasks: [zepp] });
  await mount();
  await press(host.querySelector(".expand-task"), "打开任务编辑");
  await click("批量编辑");
  const timeInput = host.querySelector<HTMLTextAreaElement>('textarea[aria-label="执行时间"]')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(timeInput, "08:30 19:45");
    timeInput.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect([...host.querySelectorAll<HTMLButtonElement>("button")].find((candidate) => candidate.textContent?.trim() === "保存修改")?.disabled).toBe(false);
  await click("保存修改");
  expect(argsOf("save_config").cfg).toMatchObject({ tasks: [{ id: zepp.id, schedule: { times: ["08:30", "19:45"] } }] });
});

it("任务保存失败时保留草稿，允许再次保存", async () => {
  backend.config = config({ tasks: [zepp] });
  let attempts = 0;
  mocks.invoke.mockImplementation((name, args) => {
    if (name === "save_config" && attempts++ === 0) return Promise.reject("磁盘不可写");
    return answer(name, args);
  });
  await mount();
  await press(host.querySelector(".expand-task"), "打开任务编辑");
  await type(input(".drawer-name"), "保留的草稿");
  await click("保存修改");
  expect(host.querySelector("[role=alert]")?.textContent).toContain("修改仍然保留");
  expect(input(".drawer-name").value).toBe("保留的草稿");
  await click("保存修改");
  expect(host.querySelector(".task-save-status")?.textContent).toContain("已保存");
});

it("恢复任务把启用状态和其它配置一起保存", async () => {
  backend.config = config({ tasks: [{ ...zepp, enabled: false }] });
  await mount();

  await click("恢复");

  expect(argsOf("save_config").cfg).toMatchObject({
    tasks: [{ id: zepp.id, enabled: true }],
  });
});

it("连续刷新日志时较旧的响应不会覆盖较新的记录", async () => {
  backend.config = config({ tasks: [zepp] });
  await mount();

  const onCloudRuns = mocks.handlers.get("cloud-runs");
  expect(onCloudRuns).toBeDefined();
  const pending: Array<(value: unknown) => void> = [];
  mocks.invoke.mockImplementation((name, args) => name === "get_logs"
    ? new Promise(resolve => pending.push(resolve))
    : answer(name, args));
  const log = (id: string, name: string) => ({
    id,
    time: "2026-12-15T09:00:00+08:00",
    trigger: "云端",
    task_id: zepp.id,
    task_name: name,
    results: [],
    success: 1,
    failed: 0,
  });

  await act(async () => {
    onCloudRuns!({ payload: null });
    onCloudRuns!({ payload: null });
  });
  expect(pending).toHaveLength(2);

  pending[1]([log("new", "较新的日志")]);
  pending[0]([log("old", "迟到的旧日志")]);
  await settle();
  await click("执行日志");

  expect(host.querySelector("#view-logs")?.textContent).toContain("较新的日志");
  expect(host.querySelector("#view-logs")?.textContent).not.toContain("迟到的旧日志");
});

it("保存完成前保留列表原值并阻止重复提交", async () => {
  backend.config = config({ tasks: [zepp] });
  let finish!: () => void;
  mocks.invoke.mockImplementation((name, args) => name === "save_config"
    ? new Promise<void>((resolve) => { finish = resolve; }) : answer(name, args));
  await mount();
  await press(host.querySelector(".expand-task"), "打开任务编辑");
  await type(input(".drawer-name"), "完成后才生效");
  await click("保存修改");
  expect(host.querySelector(".task-name")?.textContent).toBe(zepp.name);
  expect(host.querySelector(".task-save-status")?.textContent).toContain("正在保存");
  await click("保存中…");
  expect(calls("save_config")).toHaveLength(1);
  await act(async () => { finish(); });
  expect(host.querySelector(".task-name")?.textContent).toBe("完成后才生效");
  expect(host.querySelector(".task-save-status")?.textContent).toContain("已保存");
});

it("保存并关闭遇到校验错误时返回编辑区展示原因", async () => {
  backend.config = config({ tasks: [zepp] });
  await mount();
  await press(host.querySelector(".expand-task"), "打开任务编辑");
  await type(input(".drawer-name"), " ");
  await press(host.querySelector(".drawer-title button"), "关闭");
  await click("保存并关闭");
  expect(host.querySelector(".task-unsaved-dialog")).toBeNull();
  expect(host.querySelector(".task-save-error")?.textContent).toContain("请填写任务名称");
  expect(host.querySelector(".plan-drawer")).not.toBeNull();
  expect(calls("save_config")).toHaveLength(0);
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

it("快速调时可以进入完整设置，检查差异、恢复或直接保存", async () => {
  backend.config = config({ tasks: [{...zepp,schedule:{...zepp.schedule,times:['07:00']}}] });
  await mount();
  await press(host.querySelector('.task-meta'), '调整执行计划');
  await type(input('.ed-quick [aria-label="时点 1 分钟"]'), '25');
  await click('完整设置');
  expect(host.querySelector('.ed-details')?.textContent).toContain('07:00 → 07:25');
  await click('恢复原设置');
  expect(input('[aria-label="时点 1 分钟"]').value).toBe('00');
  expect(calls('save_config')).toHaveLength(0);
  await press(host.querySelector('.drawer-title button'),'关闭');
  await press(host.querySelector('.task-meta'), '调整执行计划');
  await type(input('.ed-quick [aria-label="时点 1 小时"]'), '13');
  await click('保存修改');
  expect(host.querySelector('.ed-quick')).toBeNull();
  expect(argsOf('save_config').cfg).toMatchObject({tasks:[{schedule:{times:['13:00']}}]});
});

it('复制刷步计划保留排期，重新选账号，不立即写入',async()=>{
  backend.config=config({tasks:[zepp]});
  await mount();
  await press(host.querySelector('.task-name'),'编辑');
  await press(host.querySelector('.ed-options button'),'更多操作');
  await click('复制任务');
  expect(host.querySelector('.ed-identity')?.textContent).toContain('复制任务');
  expect(input('.account-pick input').checked).toBe(false);
  expect(input('.ed-time input').value).toBe(zepp.schedule.times[0].slice(0,2));
  expect(calls('add_zepp_tasks')).toHaveLength(0);
});

it("时间轴展开和收起时都能从概览直接打开完整时间表", async () => {
  const schedule = { ...zepp.schedule, weekdays: [], times: ["08:30", "08:45", "21:10"] };
  backend.config = config({ tasks: [{ ...zepp, schedule }] });
  await mount();
  await press(host.querySelector(".day-slot-branded"), "查看相近时点");
  expect(host.querySelectorAll(".agenda-row")).toHaveLength(2);
  await press(host.querySelector('.plan-drawer [aria-label="关闭"]'), "关闭");
  for (const collapsed of [false, true]) {
    if (collapsed) await press(host.querySelector(".timeline-toggle"), "收起时间轴");
    const agenda = host.querySelector<HTMLButtonElement>(".schedule-board .agenda-open");
    expect(agenda?.getAttribute("aria-haspopup")).toBe("dialog");
    await press(agenda, "今日时间表");
    expect(Array.from(host.querySelectorAll(".agenda-row b"), time => time.textContent)).toEqual(schedule.times);
    await press(host.querySelector('.plan-drawer [aria-label="关闭"]'), "关闭");
    expect(host.querySelector(".timeline-toggle")?.getAttribute("aria-expanded")).toBe(String(!collapsed));
  }
});

it("收起时间轴保留下次执行，切换回放不会丢失收起状态", async () => {
  await mount();
  await press(host.querySelector(".timeline-toggle"), "收起时间轴");
  expect(host.querySelector('[data-compact="true"] .next-execution')).not.toBeNull();
  await press(host.querySelector(".plan-modes button:last-child"), "执行回放");
  expect(host.querySelector(".timeline-toggle")).toBeNull();
  await click("返回计划");
  expect(host.querySelector(".timeline-toggle")?.getAttribute("aria-expanded")).toBe("false");
  await press(host.querySelector(".timeline-toggle"), "展开时间轴");
  expect(host.querySelector('[data-compact="false"] .day-plot')).not.toBeNull();
});

it("连续折叠从正在显示的高度反向展开，减少动画时直接切换", async () => {
  await mount();
  const board = host.querySelector<HTMLElement>(".schedule-board")!;
  const toggle = host.querySelector<HTMLButtonElement>(".timeline-toggle")!;
  let midway = 0;
  board.getBoundingClientRect = () => new DOMRect(0, 0, 800, midway || (toggle.ariaExpanded === "false" ? 66 : 187));
  const cancel = vi.fn(() => { midway = 0; });
  const animate = vi.fn(() => ({ cancel, finished: Promise.resolve() }) as unknown as Animation);
  board.animate = animate;
  await press(toggle, "收起时间轴");
  expect(animate).toHaveBeenCalledWith([expect.objectContaining({ height: "187px" }), expect.objectContaining({ height: "66px" })], expect.anything());
  midway = 114;
  await press(toggle, "展开时间轴");
  expect(cancel).toHaveBeenCalled();
  expect(animate).toHaveBeenLastCalledWith([expect.objectContaining({ height: "114px" }), expect.objectContaining({ height: "187px" })], expect.anything());
  document.documentElement.dataset.reduceMotion = "true";
  try {
    await press(toggle, "收起时间轴");
    expect(animate).toHaveBeenCalledTimes(2);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  } finally { delete document.documentElement.dataset.reduceMotion; }
});

it("筛选不触发新增高亮，配置增删只过渡目标行并保留其他任务节点", async ({ onTestFinished }) => {
  await mount();
  const animate = vi.spyOn(motion, "animateUI");
  onTestFinished(() => animate.mockRestore());
  const search = input(".task-search input");
  await type(search, "不存在");
  await type(search, "");
  const list = host.querySelector(".task-list");
  expect(animate.mock.calls.some(([el]) => el === list)).toBe(true);
  expect(animate.mock.calls.some(([el]) => el?.matches(".task-head"))).toBe(false);
  const first = host.querySelector(".task");
  backend.config = config({ tasks: [zepp, { ...zepp, id: "new" }] });
  await emit("cloud-handoff", null);
  const added = host.querySelector('[data-task-id="new"]')!;
  expect(animate.mock.calls.some(([el, , duration]) => el === added.querySelector(".task-head") && duration === 800)).toBe(true);
  backend.config = config({ tasks: [zepp] });
  await emit("cloud-handoff", null);
  expect(animate.mock.calls.some(([el, , duration]) => el?.matches('.task-exit[aria-hidden="true"]') && duration === 140)).toBe(true);
  expect(host.querySelector(".task-exit")).toBeNull();
  expect(host.querySelector(".task")).toBe(first);
  expect(added.isConnected).toBe(false);
});

it("执行结束没有回执不报成功，真实回执区分成功与失败，时间更新保留节点", async () => {
  await mount();
  const task = host.querySelector<HTMLElement>(".task")!;
  const clock = host.querySelector<HTMLElement>(".next-execution strong")!;
  const animate = vi.fn(() => ({ finished: Promise.resolve() }) as unknown as Animation);
  clock.animate = animate;
  backend.status.running = { task_id: zepp.id, task_name: zepp.name, kind: "zepp-step" };
  await emit("run-start", null);
  expect(task.dataset.feedback).toBe("busy");
  backend.status.running = null;
  backend.status.next_run = "09:45（30分后）";
  await emit("cloud-runs", null);
  expect(task.dataset.feedback).toBeUndefined();
  expect(clock.textContent).toBe("09:45");
  expect(animate).toHaveBeenCalledTimes(1);
  for (const success of [true, false]) {
    backend.logs = [{ id: String(success), task_id: zepp.id, task_name: zepp.name, trigger: "定时", time: "2026-06-20 09:45:00",
      success: +success, failed: +!success, results: [{ user: "138***1234", success, step: 200, cloud_step: success ? 200 : null,
        message: success ? "成功" : "写入失败", device: "设备", elapsed_ms: 10, from_cache: false }] }];
    await emit("cloud-runs", null);
    expect(task.dataset.feedback).toBe(success ? "ok" : "warn");
  }
  expect(animate).toHaveBeenCalledTimes(1);
});

it("云端作业结束不代表成功，只有对应设备的新回执触发成功高亮", async () => {
  backend.cloud = cloudState({ logged_in: true, account_email: email, device_id: 1 });
  const job = { id: "job", task_local_id: zepp.id, device_id: 2, kind: zepp.kind, business_day: "2026-06-20",
    trigger: "定时", status: "running", updated_at: 2, detail: "执行中" };
  backend.cloudDashboard = { ...dashboard, jobs: [job] };
  await mount();
  const row = host.querySelector<HTMLElement>(".remote-task .task-head")!;
  const animate = vi.fn(() => ({ finished: Promise.resolve() }) as unknown as Animation);
  row.animate = animate;
  const refresh = async (last_sync: number) => {
    backend.cloud = cloudState({ ...backend.cloud, last_sync });
    await emit("cloud-handoff", null);
  };
  backend.cloudDashboard = { ...dashboard, jobs: [{ ...job, status: "done", updated_at: 3 }] };
  await refresh(1);
  expect(row.textContent).toContain("已完成");
  expect(animate).not.toHaveBeenCalled();
  expect(getPet().flash?.clip).not.toBe("success");
  const run = { id: "new", task_local_id: zepp.id, device_id: 2, trigger: "定时", outcome: "success", detail: "成功", created_at: 4 };
  backend.cloudDashboard = { ...dashboard, runs: [run] };
  await refresh(2);
  expect(getPet().flash?.clip).toBe("success");
  expect(animate).toHaveBeenCalledWith(expect.arrayContaining([expect.objectContaining({ backgroundColor: "var(--ok-soft)" })]), expect.anything());
  await refresh(3);
  expect(animate).toHaveBeenCalledTimes(1);
  expect(getPet().successCount).toBe(1);
  backend.cloudDashboard = { ...dashboard, runs: [run, { ...run, device_id: 1, outcome: "failed", id: "wrong", created_at: 5 }] };
  await refresh(4);
  expect(getPet().flash?.clip).toBe("success");
  backend.cloudDashboard = { ...dashboard, runs: [{ ...run, outcome: "failed", id: "failed", created_at: 6 }] };
  await refresh(5);
  expect(getPet().flash?.clip).toBe("concern");
});

it("回放切换保留摘要按钮焦点，前后过渡方向跟随所选记录", async () => {
  backend.logs = ["08:00", "10:00"].map(time => ({ id: time, task_id: zepp.id, task_name: zepp.name,
    trigger: "定时", time: "2026-06-20 " + time + ":00", success: 0, failed: 0, results: [] }));
  await mount();
  const summary = host.querySelector<HTMLElement>(".replay-summary")!;
  const detail = summary.querySelector("button")!;
  const animate = vi.fn(() => ({ finished: Promise.resolve() }) as unknown as Animation);
  summary.animate = animate;
  detail.focus();
  for (const [label, x] of [["上一条", -6], ["下一条", 6]] as const) {
    await press(host.querySelector('button[aria-label="' + label + '"]'), label);
    expect(document.activeElement).toBe(detail);
    expect(animate).toHaveBeenLastCalledWith([expect.objectContaining({ transform: "translateX(" + x + "px)" }), expect.anything()], expect.anything());
  }
});
