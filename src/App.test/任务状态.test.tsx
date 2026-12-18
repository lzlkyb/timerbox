import { expect, it, vi } from "vitest";
import type { RunRecord, SiteTemplate } from "../api";
import { runSummary } from "../执行明细";
import { taskResult } from "../planState";
import {
  answer, backend, button, checkin, click, config, connection, host, mocks, mount,
  setupAppTest, signed, tpl, zepp,
} from "./harness";

setupAppTest();

const today = "2026-12-15";
const row = {
  user: "138***1234", success: false, device: "云端", message: "结果待核实：请打开 Zepp Life 核对当天的步数",
  step: null, cloud_step: null, elapsed_ms: 0, from_cache: false,
};
const log: RunRecord = {
  id: "cloud-old", time: today + " 09:00:00", task_id: zepp.id, task_name: zepp.name,
  trigger: "云端", success: 0, failed: 1, results: [row],
};
const attention = () => button("待处理")?.dataset.count;
const action = () => host.querySelector<HTMLButtonElement>(".task-actions button");
const summary = () => host.querySelector(".task-result")?.textContent;

const receipt = { ...log, task_id: checkin.id, results: [], failed: 0,
  checkin: { ...signed, business_day: today, outcome: { code: "unconfirmed" as const, detail: "没有回执" } } };

it.each([
  ["同名换绑", "old", signed.account, false],
  ["同一绑定改名", connection.id, "原名称", true],
  ["旧记录无标识", null, signed.account, true],
] as const)("站点签到用连接标识判断%s", async (_, connection_id, account, current) => {
  vi.setSystemTime(new Date(today + "T12:00:00"));
  backend.config = config({ tasks: [checkin], site_connections: [connection] });
  const record = { ...receipt, connection_id, checkin: { ...receipt.checkin, account } };
  backend.logs = [record];
  await mount();
  expect(action()?.textContent).toBe(current ? "查看结果" : "执行");
  expect(attention()).toBe(current ? "1" : "0");
  expect(summary()).toContain(current ? "签到待确认" : "历史账号记录");
});

it.each([
  ["同名换绑", "new", "old", "当前名称", false],
  ["同一绑定改名", "new", "new", "原名称", true],
  ["旧任务缺标识", undefined, "new", "原名称", false],
  ["旧日志缺标识", "new", null, "当前名称", true],
] as const)("后台签到用绑定标识判断%s", (_, binding, binding_id, account, current) => {
  const task = { ...checkin, kind: "daily-checkin" as const, site: "workbuddy" as const, name: "当前名称", binding_id: binding };
  const record = { ...receipt, binding_id, checkin: { ...receipt.checkin, template_id: "workbuddy-checkin", account } };
  expect(taskResult(task, record, undefined, task.name, today)).toMatchObject({
    accountChanged: !current, uncertain: current, attention: current,
  });
});

it("旧云端刷步待核实在摘要、卡片及日志中均不计失败，也不提供重复执行", async () => {
  vi.setSystemTime(new Date(today + "T12:00:00"));
  backend.config = config({ tasks: [{ ...zepp, cloud: true }], accounts: [{ id: "acc-1", user: "13800001234", password: "", enabled: true }] });
  backend.logs = [log];
  await mount();
  expect(summary()).toContain("待核实");
  expect(summary()).not.toContain("失败");
  expect(runSummary(log)).toContain("待核实");
  expect(action()?.textContent).toBe("查看结果");
  expect(attention()).toBe("1");
  await click("执行日志");
  await click("筛选");
  expect(button("失败 0")).toBeDefined();
  expect(button("待核实 1")).toBeDefined();
  expect(host.querySelector("#run-cloud-old .secondary-badge")?.textContent).toBe(runSummary(log));
});

it("多账号摘要区分待核实和真实失败", () => {
  const results = [row, { ...row, user: "b", success: true, message: "成功" }, { ...row, user: "c", message: "提交失败" }];
  expect(runSummary({ ...log, results, success: 1, failed: 2 })).toBe("成功 1 · 失败 1 · 待核实 1");
});

it("云端与日志取最新回执，旧账号和上个业务日都不阻止今天执行", () => {
  const task = { ...zepp, cloud: true };
  const run = { id: "new", task_local_id: task.id, business_day: today, account: row.user,
    outcome: "uncertain", trigger: "定时", detail: "", created_at: Date.parse(today + "T10:00:00") / 1000 };
  const progress = (patch: Partial<typeof run>) => taskResult(task, log, { run: { ...run, ...patch } }, row.user, today);
  expect(progress({})).toMatchObject({ attention: true, uncertain: true });
  expect(progress({ account: "old" })).toMatchObject({ attention: false, uncertain: false, summary: "历史账号记录" });
  expect(progress({ business_day: "2026-12-14" })).toMatchObject({ attention: false, uncertain: false });
  expect(progress({ outcome: "success" })).toMatchObject({ attention: false, uncertain: false, summary: "成功" });
  expect(progress({ outcome: "success", created_at: 1 })).toMatchObject({ attention: true, uncertain: true });
});

it("刷步按读数业务日判断，旧记录回退到日志日期", () => {
  const previous = { ...row, reading: { business_day: "2026-12-14" } };
  expect(taskResult(zepp, { ...log, results: [previous] }, undefined, row.user, today).uncertain).toBe(false);
  expect(taskResult(zepp, log, undefined, row.user, today).uncertain).toBe(true);
  expect(taskResult(zepp, log, undefined, row.user, "2026-12-16").attention).toBe(false);
});

const relay: SiteTemplate = {
  id: "custom:relay.example",
  version: 1,
  label: "Relay",
  origin: "https://relay.example",
  action: { Click: { status: { api: "/api/user/self" } } },
  methods: [{ id: "github", label: "GitHub", verified: false }],
};

it("当天有待核实回执仍可再次只读核验，其他站点仍需跨日验收", async () => {
  vi.setSystemTime(new Date(today + "T12:00:00"));
  const normal = { ...checkin, id: "normal", connection: "other", template: relay.id };
  backend.templates = [tpl, relay];
  backend.config = config({ tasks: [checkin, normal], site_connections: [
    { ...connection, login_method: "site", verification: undefined },
    { ...connection, id: "other", template: relay.id, verification: undefined },
  ] });
  backend.logs = [receipt];
  await mount();
  expect(action()?.textContent).toBe("执行");
  expect(action()?.disabled).toBe(false);
  expect(summary()).toContain("待确认");
  expect(host.querySelector('[data-task-id="normal"] .task-result')?.textContent).toContain("待验证");
});

it("AgentRouter 绑定 GitHub 后无需跨日验收，可单独或批量执行", async () => {
  backend.config = config({ tasks: [checkin], site_connections: [{ ...connection, login_method: "github", verification: undefined }] });
  mocks.invoke.mockImplementation((name, args) => name === "preview_run_now" ? Promise.resolve([checkin.id]) : answer(name, args));
  await mount();
  expect(attention()).toBe("0");
  expect(action()?.disabled).toBe(false);
  expect(host.querySelector(".task-result")?.textContent).not.toContain("待验证");
  expect(button("执行本机任务")?.disabled).toBe(false);
  await click("执行本机任务");
  expect(button("确认执行 1 项")?.disabled).toBe(false);
});

it("AgentRouter 站内只读核验无需跨日验收，可单独或批量执行", async () => {
  backend.config = config({ tasks: [checkin], site_connections: [{ ...connection, login_method: "site", verification: undefined }] });
  backend.templates = [{ ...tpl, methods: [{ id: "site", label: "站内登录", verified: false }] }];
  mocks.invoke.mockImplementation((name, args) => name === "preview_run_now" ? Promise.resolve([checkin.id]) : answer(name, args));
  await mount();
  expect(attention()).toBe("0");
  expect(action()?.disabled).toBe(false);
  expect(button("执行本机任务")?.disabled).toBe(false);
  await click("执行本机任务");
  expect(button("确认执行 1 项")?.disabled).toBe(false);
});

it.each([
  ["历史账号", "other", today, false],
  ["上个业务日", connection.account_label, "2026-12-14", false],
  ["当前账号当天", connection.account_label, today, true],
] as const)("%s的未确认记录仅在账号和业务日均匹配时限制执行", async (_, account, business_day, current) => {
  vi.setSystemTime(new Date(today + "T12:00:00"));
  backend.config = config({ tasks: [checkin], site_connections: [connection] });
  backend.logs = [{ ...receipt, checkin: { ...receipt.checkin, account, business_day } }];
  await mount();
  expect(action()?.textContent).toBe(current ? "查看结果" : "执行");
  expect(attention()).toBe(current ? "1" : "0");
  if (account !== connection.account_label) expect(summary()).toContain("历史账号");
  await click("执行日志");
  await click("筛选");
  expect(button("待核实 1")).toBeDefined();
});
