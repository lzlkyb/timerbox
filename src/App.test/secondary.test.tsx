import { act } from "react";
import { expect, it, vi } from "vitest";
import type { RunRecord, ZeppStepTask } from "../api";
import LogsView from "../App/views/LogsView";
import { issueStorageKey } from "../App/views/cloudIssues";
import { localDay } from "../App/views/AccountAssets";
import {
  argsOf, backend, button, calls, checkin, click, cloudState, config, connection, host, input,
  mount, press, root, setupAppTest, signed, type, zepp,
} from "./harness";

setupAppTest();

async function action(scope: string, text: string) {
  const buttons = host.querySelectorAll<HTMLButtonElement>(scope + " button");
  await press([...buttons].find(button => button.textContent?.trim() === text), text);
}

it("同站点两个账号分别展示，按昵称搜索后能定位正确的计划", async () => {
  const daily = { ...zepp, kind: "daily-checkin" as const, site: "workbuddy" as const };
  backend.config = config({ tasks: [{ ...daily, id: "home", name: "个人账号" }, { ...daily, id: "work", name: "工作账号", cloud: true }] });
  await mount();
  await click("账号");
  expect(host.querySelectorAll(".workspace-assets details")).toHaveLength(2);
  await type(input('#view-accounts input[type="search"]'), "工作");
  expect(host.querySelectorAll(".workspace-assets details")).toHaveLength(1);
  const entry = host.querySelector<HTMLElement>(".workspace-assets summary")!;
  expect(entry.textContent).toContain("云端");
  await act(async () => entry.click());
  expect(host.querySelector(".workspace-assets details[open]")?.textContent).toContain("WorkBuddy");
  await action("#view-accounts", "查看计划");
  await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  expect(document.activeElement?.closest(".task")?.getAttribute("data-task-id")).toBe("work");
});

it("账号搜索时仅在分区标题汇总已启用数量", async () => {
  backend.config = config({
    accounts: [
      { id: "acc-1", user: "13800001111", password: "", enabled: true },
      { id: "acc-2", user: "13900002222", password: "", enabled: false },
    ],
    tasks: [
      { ...(zepp as ZeppStepTask), id: "za", name: "早间计划", account_id: "acc-1" },
      { ...(zepp as ZeppStepTask), id: "zb", name: "晚间计划", account_id: "acc-2" },
    ],
  });
  await mount();
  await click("账号");
  await type(input('#view-accounts input[type="search"]'), "138");
  expect(host.querySelector("#account-zepp")?.textContent).toContain("Zepp Life · 1 / 1 已启用");
  expect(host.querySelector("#view-accounts .account-summary")).toBeNull();
});

it("日志摘要不会把云端连接恢复事件计作任务成功", async () => {
  backend.logs = [{
    id: "cloud-recovered", time: "2026-12-17 09:00:00", trigger: "系统", task_id: "", task_name: "",
    success: 0, failed: 0, results: [], system_event: { category: "控制台连接恢复", detail: "连接已恢复", level: "info" },
  } as RunRecord];
  await mount();
  await click("执行日志");
  expect(host.querySelector("#run-cloud-recovered .secondary-badge")?.textContent).toBe("连接恢复");
  expect(button("全部 1")).toBeDefined();
  expect(button("失败 0")).toBeDefined();
});

it("账号页的签到平台、站点授权与 Zepp 账号各显示对应官方标识", async () => {
  const daily = { ...zepp, id: "wb", name: "WorkBuddy 签到", kind: "daily-checkin" as const, site: "workbuddy" as const };
  backend.config = config({
    tasks: [daily, { ...checkin, id: "ar-task" }],
    site_connections: [connection],
  });
  await mount();
  await click("账号");
  const view = host.querySelector("#view-accounts")!;
  // 按任务绑定的 WorkBuddy 行
  const dailyLogo = [...view.querySelectorAll(".workspace-assets summary .site-logo img")]
    .map((img) => img.getAttribute("src") || "");
  expect(dailyLogo.some((src) => src.startsWith("data:image/svg+xml"))).toBe(true);
  // 站点授权行（AgentRouter）：使用中性标准边框，不加蓝色外环
  expect(view.querySelector("article.site-account .secondary-line .site-logo.is-ring")).toBeNull();
  // Zepp Life 账号列表：不再用通用人形线条图标
  const zeppRow = view.querySelector(".account-list .account .account-identity");
  expect(zeppRow?.querySelector(".site-logo img")?.getAttribute("src")).toMatch(/^data:image\/png/);
  expect(zeppRow?.querySelector("svg")).toBeNull();
});

it("WorkBuddy 任务在账号页显示登录授权剩余天数", async () => {
  const daily = { ...zepp, id: "wb", name: "WorkBuddy 签到", kind: "daily-checkin" as const, site: "workbuddy" as const };
  backend.config = config({ tasks: [daily] });
  await mount();
  await click("账号");
  expect(host.querySelector("#view-accounts")?.textContent).toContain("登录授权还剩 7 天");
  expect(argsOf("workbuddy_login_state")).toMatchObject({ taskId: "wb" });
});

it("相同掩码按授权分开，异常筛选保留受影响任务，重新授权使用原连接", async () => {
  backend.config = config({
    site_connections: [{ ...connection, auth_state: "needs-auth" }, { ...connection, id: "c2" }],
    tasks: [checkin, { ...checkin, id: "b", name: "第二个任务" }, { ...checkin, id: "c", name: "正常任务", connection: "c2" }],
  });
  await mount();
  await click("账号");
  const page = host.querySelector("#view-accounts")!;
  expect(page.querySelectorAll("article")).toHaveLength(2);
  expect(page.textContent).toContain("影响 2 项任务");
  await action("#view-accounts", "只看异常");
  expect(page.textContent).not.toContain("正常任务");
  await action("#view-accounts", "解绑");
  expect(calls("unbind_site_account")).toHaveLength(0);
  expect(page.textContent).toContain("2 项关联任务会保留");
  await action("#view-accounts", "重新授权");
  expect(argsOf("start_site_bind")).toMatchObject({ connection: connection.id, task: checkin.id });
});

const row = { user: "ac***1", device: "设备一", success: true, step: 100, cloud_step: 100, message: "已校验", elapsed_ms: 10, from_cache: false };
const record: RunRecord = {
  id: "first", time: "2026-12-14 12:00:00", task_id: zepp.id, task_name: zepp.name, trigger: "定时", success: 1, failed: 1,
  results: [row, { ...row, user: "ac***2", device: "设备二", success: false, message: "失败" }],
};
const pending: RunRecord = {
  ...record, id: "second", time: "2026-12-15 08:00:00", task_id: checkin.id, task_name: checkin.name,
  results: [], success: 0, checkin: { ...signed, outcome: { code: "needs-verification", detail: "回执延迟" } },
};

async function select(label: string, value: string) {
  const field = host.querySelector<HTMLSelectElement>('select[aria-label="' + label + '"]')!;
  await act(async () => {
    field.value = value;
    field.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

it("日志按时间排序，待核实与失败分开，账号和设备必须命中同一个结果", async () => {
  backend.logs = [record, pending];
  await mount();
  await click("执行日志");
  const ids = () => [...host.querySelectorAll("#view-logs .log-item")].map(article => article.id);
  expect(ids()).toEqual(["run-second", "run-first"]);
  expect(button("全部 2")).toBeDefined();
  expect(button("失败 1")).toBeDefined();
  expect(button("待核实 1")).toBeDefined();
  const search = input('#view-logs input[type="search"]');
  await type(search, "AC***1");
  expect(ids()).toEqual(["run-first"]);
  await action("#view-logs", "筛选");
  await action("#view-logs", "失败 0");
  expect(ids()).toEqual([]);
  await type(search, "");
  await action("#view-logs", "待核实 1");
  expect(ids()).toEqual(["run-second"]);
  await action("#view-logs", "失败 1");
  expect(ids()).toEqual(["run-first"]);
  await select("筛选账号", "ac***2");
  await select("筛选设备", "设备一");
  expect(ids()).toEqual([]);
  await select("筛选设备", "设备二");
  expect(ids()).toEqual(["run-first"]);
  await type(input('#view-logs input[type="date"]'), "2026-12-15");
  expect(ids()).toEqual([]);
  await action("#view-logs", "清除筛选");
  expect(ids()).toHaveLength(2);
});

it("日志筛选收进面板，已选条件显示可移除的 chips，无筛选时隐藏清除", async () => {
  backend.logs = [record, pending];
  await mount();
  await click("执行日志");
  expect(host.querySelector("#log-filter-panel")).toBeNull();
  expect(button("清除筛选")).toBeUndefined();
  await action("#view-logs", "筛选");
  expect(host.querySelector("#log-filter-panel")).not.toBeNull();
  await action("#view-logs", "失败 1");
  expect(host.querySelector(".filter-chip")).toBeNull();
  expect(button("清除筛选")).toBeDefined();
  await action("#view-logs", "全部 2");
  await select("筛选设备", "设备一");
  const chip = host.querySelector<HTMLButtonElement>('.filter-chip[aria-label="移除筛选 设备"]')!;
  expect(chip.textContent).toContain("设备：设备一");
  await press(chip, "移除设备筛选");
  expect(host.querySelectorAll("#view-logs .log-item")).toHaveLength(2);
  expect(host.querySelector(".filter-chip")).toBeNull();
});

it("从计划定位日志时清除冲突筛选、展开结果，返回原任务", async () => {
  const onViewTask = vi.fn();
  const props = { active: true, logs: [record, pending], last: null, onClear: vi.fn(), onViewTask };
  await act(async () => root.render(<LogsView {...props} />));
  await action("#view-logs", "筛选");
  await action("#view-logs", "失败 1");
  await act(async () => root.render(<LogsView {...props} focusRun={{ id: pending.id }} />));
  await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  expect(document.activeElement?.id).toBe("run-second");
  expect(host.querySelector("#run-second details[open] summary.log-overview")).not.toBeNull();
  await action("#run-second", "回到计划");
  expect(onViewTask).toHaveBeenCalledWith(checkin.id);
});

it("同一账号反复授权仍算一个账号，日志筛选和资产卡不拆行", async () => {
  const daily = { ...zepp, kind: "daily-checkin" as const, site: "workbuddy" as const };
  backend.config = config({ tasks: [{ ...daily, id: "work", name: "工作账号" }], daily_bindings: { work: "new-binding" } });
  backend.logs = ["b1", "b2"].map((binding_id, index) => ({
    ...pending, id: "same-" + index, task_id: "work", task_name: "工作账号", binding_id,
    checkin: { ...signed, site: "WorkBuddy", template_id: "workbuddy-checkin", account: "相同昵称",
      receipt_account_key: "workbuddy:" + "a".repeat(64),
      outcome: { code: "checked-in", receipt: "签到成功" }, balance: { reward: { amount: index ? 200 : 100, unit: "积分" } } },
  }));
  await mount();
  await click("执行日志");
  // 账号筛选只改变结果集，资产统计集中放在账号页。
  expect(host.querySelectorAll("#view-logs .account-asset")).toHaveLength(0);
  await action("#view-logs", "筛选");
  const accountSelect = host.querySelector<HTMLSelectElement>('select[aria-label="筛选账号"]')!;
  expect([...accountSelect.options].map(option => option.textContent)).toEqual(["全部账号", "WorkBuddy · 相同昵称"]);
  const target = accountSelect.options[1].value;
  await select("筛选账号", target);
  expect([...host.querySelectorAll("#view-logs .log-item")].map(row => row.id)).toEqual(["run-same-0", "run-same-1"]);
  expect(host.querySelectorAll("#view-logs .account-asset")).toHaveLength(0);
  await click("账号");
  expect(host.querySelector("#view-accounts .account-login-label")?.textContent).toContain("首次执行后显示账号回执");
  expect(host.querySelectorAll("#view-accounts .account-asset")).toHaveLength(1);
  expect(host.querySelector("#view-accounts")?.textContent).not.toContain("站点暂未提供");
  const viewLog = host.querySelector<HTMLButtonElement>("#view-accounts .account-asset .btn");
  await press(viewLog, "查看执行明细");
  await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  expect(host.querySelector("#view-logs")?.hasAttribute("hidden")).toBe(false);
  expect(document.activeElement?.id).toBe("run-same-0");
});

it("账号资产默认收起到 5 行，可展开，WorkBuddy 显示剩余积分", async () => {
  const daily = { ...zepp, kind: "daily-checkin" as const, site: "workbuddy" as const };
  backend.config = config({ tasks: [{ ...daily, id: "work", name: "工作账号" }], daily_bindings: { work: "new-binding" } });
  backend.logs = Array.from({ length: 7 }, (_, index) => ({
    ...pending, id: "asset-" + index, task_id: "work", task_name: "工作账号", binding_id: "b-" + index,
    checkin: { ...signed, site: "WorkBuddy", template_id: "workbuddy-checkin", account: "昵称" + index,
      outcome: { code: "checked-in", receipt: "签到成功" },
      balance: { reward: { amount: 100, unit: "积分" }, credits: { remaining: index ? 1200 + index : 595.32000656, at: "2026-12-17 09:00:00" } } },
  }));
  await mount();
  await click("账号");
  const assets = host.querySelectorAll("#view-accounts .account-asset");
  expect(assets).toHaveLength(5);
  const more = host.querySelector<HTMLButtonElement>("#view-accounts .asset-more")!;
  expect(more.textContent).toContain("展开其余 2 个账号");
  expect(assets[0].textContent).toContain("剩余积分");
  expect(assets[0].textContent).toContain("595.32 积分");
  expect(assets[0].textContent).not.toContain("595.32000656");
  expect(assets[1].textContent).toContain("1,201 积分");
  await press(more, "展开其余");
  expect(host.querySelectorAll("#view-accounts .account-asset")).toHaveLength(7);
});

it("AgentRouter 账号资产余额按美元显示两位小数", async () => {
  const daily = { ...zepp, kind: "daily-checkin" as const, site: "agentrouter" as const };
  backend.config = config({ tasks: [{ ...daily, id: "ar", binding_id: "ar-me", name: "AgentRouter 签到" }] });
  backend.logs = [{
    ...pending, id: "ar-0", binding_id: "ar-me", task_id: "ar", task_name: "AgentRouter 签到",
    checkin: { ...signed, site: "AgentRouter", template_id: "agentrouter.daily-login", account: "me",
      outcome: { code: "checked-in", receipt: "签到成功" },
      balance: { after: { quota: 150_000, per_unit: 500_000 }, after_at: "2026-12-18 09:00:00" } },
  }];
  await mount();
  await click("账号");
  const asset = host.querySelector("#view-accounts .account-asset");
  expect(asset?.textContent).toContain("余额");
  expect(host.querySelector(".workspace-assets summary")?.textContent).toContain("$0.30");
  expect(asset?.textContent).toContain("$0.30");
  expect(asset?.textContent).not.toContain("$0.300000");
});

it("外观偏好生效，通知测试和诊断仅响应主动点击", async () => {
  await mount();
  await click("设置");
  await action("#view-settings", "深色");
  expect(host.querySelectorAll(".settings-theme-options button")).toHaveLength(3);
  expect(host.querySelector('.settings-theme-options [aria-pressed="true"]')?.textContent).toBe("深色");
  expect(document.documentElement.dataset.theme).toBe("dark");
  await act(async () => input("#motion").click());
  expect(localStorage.getItem("timerbox.reducedMotion")).toBe("true");
  expect(calls("plugin:notification|notify")).toHaveLength(0);
  await action("#view-settings", "测试通知");
  expect(calls("plugin:notification|notify")).toHaveLength(1);
  await click("关于与更新");
  await action("#view-settings", "打开日志文件");
  expect(calls("open_log_file")).toHaveLength(1);
  expect(host.querySelector("#view-settings")?.textContent).toContain("/tmp/timerbox.log");
  expect(calls("export_diagnostics")).toHaveLength(0);
  await action("#view-settings", "导出诊断");
  expect(calls("export_diagnostics")).toHaveLength(1);
});

it("账号页只列出绑定到该账号的刷步任务，搜索也按绑定归属", async () => {
  backend.config = config({
    accounts: [
      { id: "acc-1", user: "13800001111", password: "", enabled: true },
      { id: "acc-2", user: "13900002222", password: "", enabled: true },
    ],
    tasks: [
      { ...(zepp as ZeppStepTask), id: "za", name: "早间计划", account_id: "acc-1" },
      { ...(zepp as ZeppStepTask), id: "zb", name: "晚间计划", account_id: "acc-2" },
      { ...(zepp as ZeppStepTask), id: "zc", name: "未绑定计划", account_id: "" },
    ],
  });
  await mount();
  await click("账号");
  const rows = () => [...host.querySelectorAll<HTMLElement>("#view-accounts .account")];
  expect(rows()).toHaveLength(2);
  expect(rows()[0].textContent).toContain("早间计划");
  expect(rows()[0].textContent).not.toContain("晚间计划");
  expect(rows()[1].textContent).toContain("晚间计划");
  expect(rows()[1].textContent).not.toContain("早间计划");
  expect(host.querySelector("#view-accounts")?.textContent).not.toContain("未绑定计划");

  await type(input('#view-accounts input[type="search"]'), "晚间");
  expect(rows()).toHaveLength(1);
  expect(rows()[0].textContent).toContain("139***2222");
});

it.each([true, false])("云端回执只定位同一条执行记录，同任务的其他记录保持收起（已同步：%s）", async synced => {
  const email = "a@example.com";
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: email, device_id: 1, last_sync: 123 });
  backend.cloudDashboard = {
    email, is_admin: false, jobs: [], devices: [], tasks: [],
    runs: [{ id: "abc", task_local_id: pending.task_id, device_id: 1, outcome: "needs_auth", detail: "会话过期", trigger: "自动", created_at: Math.floor(Date.now() / 1000) }],
  };
  backend.logs = [{ ...pending, id: "cloud-other" }];
  if (synced) backend.logs.push({ ...pending, id: "cloud-abc" });
  await mount();
  await click("云端");
  await action("#view-cloud", "查看回执");
  await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  expect(document.activeElement?.id).toBe("run-cloud-abc");
  expect(host.querySelector("#run-cloud-other details[open]")).toBeNull();
  const target = host.querySelector("#run-cloud-abc")!;
  if (synced) expect(target.querySelector("details[open]")).not.toBeNull();
  else expect(target.textContent).toContain("本机暂无对应日志");
});

it("异机同 ID 的异常只关联来源设备，旧记录不猜，普通账号可回到云端计划", async () => {
  const email = "a@example.com";
  const now = Math.floor(Date.now() / 1000);
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: email, device_id: 1, last_sync: 123 });
  const task = { local_id: zepp.id, kind: zepp.kind, enabled: true, executor: "cloud" as const, schedule: null, updated_at: 1 };
  const run = { task_local_id: zepp.id, outcome: "needs_auth", detail: "会话过期", trigger: "自动", created_at: now };
  backend.cloudDashboard = {
    email, is_admin: false, jobs: [],
    devices: [{ id: 2, name: "电脑二", created_at: 1, last_seen_at: null }],
    tasks: [
      { ...task, device_id: 1, device_name: "电脑一", name: "本机同名编号" },
      { ...task, device_id: 2, device_name: "电脑二", name: "异机同名编号" },
    ],
    runs: [{ ...run, id: "1", device_id: 2 }, { ...run, id: "2" }, { ...run, id: "3", outcome: "checked", device_id: 1 }],
  };
  await mount();
  await click("云端");
  const page = host.querySelector("#view-cloud")!;
  expect(page.textContent).not.toContain("管理员");
  expect(page.querySelector('[data-issue-id="1"]')?.textContent).toContain("异机同名编号");
  expect(page.querySelector('[data-issue-id="2"]')?.textContent).toContain("来源设备未知");
  await action('[data-issue-id="1"]', "查看回执");
  const receipt = host.querySelector("#run-cloud-1")!;
  expect(receipt.textContent).toContain("异机同名编号");
  expect(receipt.textContent).toContain("电脑二");
  expect(receipt.textContent).not.toContain("本机同名编号");
  await click("云端");
  await action("#view-cloud", "查看全部异常（2）");
  expect(page.textContent).toContain("异机同名编号");
  expect(page.textContent).toContain("来源设备未知");
  expect(page.textContent).not.toContain("本机同名编号");
  await action("#view-cloud", "设备");
  await action("#view-cloud", "查看任务");
  expect(page.textContent).not.toContain("本机同名编号");
  await action("#view-cloud", "异机同名编号");
  expect(host.querySelector("#view-plan")?.hasAttribute("hidden")).toBe(false);
  expect(host.querySelector('.task-filter [aria-pressed="true"]')?.textContent).toContain("云端");
});

it("多账号用量：汇总 6 次、单账号筛选 3 次，缺失资产不显示无效占位", async () => {
  const day = localDay();
  const daily = { ...zepp, kind: "daily-checkin" as const, site: "workbuddy" as const };
  const checkinOf = (account: string, signedIn = false) => ({
    ...signed, site: "WorkBuddy", template_id: "workbuddy-checkin", account, business_day: day,
    outcome: { code: "checked-in" as const, receipt: "签到成功" },
    balance: signedIn ? { credits: { remaining: 300, at: day + " 09:00:00" } } : undefined,
  });
  backend.logs = ["甲", "乙"].flatMap((account, index) => [0, 1, 2].map(step => ({
    ...pending, id: `usage-${index}-${step}`, task_id: "work", task_name: "工作账号", time: `${day} 1${step}:00:00`,
    connection_id: "c1", checkin: checkinOf(account + "昵称", account === "甲" && step === 0),
  })));
  backend.config = config({
    tasks: [{ ...daily, id: "work", name: "工作账号" }],
    site_connections: [{ ...connection, id: "c1", auth_state: "ok", paused_tasks: [] }],
  });
  await mount();
  await click("账号");
  const summary = host.querySelector("#view-accounts .asset-summary")!;
  expect(summary.textContent).toContain("账号 2 个");
  expect(summary.textContent).toContain("今日执行合计 6 次");
  expect(summary.textContent).toContain("累计执行合计 6 次");
  const cards = [...host.querySelectorAll("#view-accounts .account-asset")];
  expect(cards).toHaveLength(2);
  expect(cards.every(card => card.textContent?.includes("今日执行3 次"))).toBe(true);
  expect(cards.every(card => card.textContent?.includes("最近结果：签到成功"))).toBe(true);
  expect(cards.every(card => card.textContent?.includes("授权状态：已授权"))).toBe(true);
  expect(cards.every(card => card.textContent?.includes("相关任务：工作账号 ×3"))).toBe(true);
  // 甲账号第一条有真实积分，乙账号没有回执字段时不伪造余额或积分数值
  const withCredits = cards.find(card => card.textContent?.includes("300 积分"))!;
  expect(withCredits.textContent).not.toContain("剩余积分未知");
  const missing = cards.find(card => card !== withCredits)!;
  expect(missing.textContent).not.toContain("剩余积分");
  expect(missing.textContent).not.toContain("余额");
  expect(missing.textContent).not.toContain("第三方总积分：未知");

  await click("执行日志");
  await action("#view-logs", "筛选");
  const accountSelect = host.querySelector<HTMLSelectElement>('select[aria-label="筛选账号"]')!;
  const target = [...accountSelect.options].find(option => option.textContent?.includes("甲昵称"))!.value;
  await select("筛选账号", target);
  expect(host.querySelectorAll("#view-logs .log-item")).toHaveLength(3);
  expect(button("全部 3")).toBeDefined();
  expect(host.querySelector("#view-logs .account-assets")).toBeNull();
});

it("云端概览合并近期异常，可单条忽略并在执行记录保留", async () => {
  const email = "a@example.com";
  const now = Math.floor(Date.now() / 1000);
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: email, device_id: 1, last_sync: 123, origin: "https://a.example" });
  backend.cloudDashboard = {
    email, is_admin: false, tasks: [], devices: [], jobs: [],
    runs: [
      { id: "r1", device_id: 1, task_local_id: "zepp-step", outcome: "failed", detail: "网络错误", trigger: "schedule", created_at: now },
      { id: "r2", device_id: 1, task_local_id: "zepp-step", outcome: "needs_auth", detail: "授权过期", trigger: "schedule", created_at: now - 60 },
      { id: "r3", device_id: 1, task_local_id: "zepp-step", outcome: "checked", detail: "签到成功", trigger: "schedule", created_at: now - 120 },
    ],
  };
  await mount();
  await click("云端");
  const page = host.querySelector("#view-cloud")!;
  expect(page.textContent).toContain("近期异常 2 条");
  expect(page.textContent).toContain("网络错误");
  await press(page.querySelector<HTMLButtonElement>('[data-dismiss-kind="run"][data-dismiss-id="r1"]'), "忽略");
  expect(page.textContent).toContain("近期异常 1 条");
  expect(page.textContent).not.toContain("网络错误");
  expect(JSON.parse(localStorage.getItem(issueStorageKey("https://a.example", email)) ?? "{}")).toEqual({ run: ["r1"], job: [] });
  // 旧服务端没有 acked_at 字段：只做本地忽略，不发送确认请求
  expect(calls("ack_app_cloud_issues")).toHaveLength(0);
  await action("#view-cloud", "执行记录");
  const row = page.querySelector<HTMLElement>('.cloud-list-row[data-issue-id="r1"]');
  expect(row?.textContent).toContain("网络错误");
  expect(row?.textContent).toContain("已忽略");
});

it("云端支持确认时全部忽略会提交确认，刷新后仍保持忽略", async () => {
  const email = "a@example.com";
  const now = Math.floor(Date.now() / 1000);
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: email, device_id: 1, last_sync: 123, origin: "https://a.example" });
  backend.cloudDashboard = {
    email, is_admin: false, tasks: [], devices: [],
    runs: [
      { id: "r1", device_id: 1, task_local_id: "zepp-step", outcome: "failed", detail: "网络错误", trigger: "schedule", created_at: now, acked_at: null },
      { id: "r2", device_id: 1, task_local_id: "zepp-step", outcome: "needs_auth", detail: "授权过期", trigger: "schedule", created_at: now - 60, acked_at: null },
    ],
    jobs: [
      { id: "j1", device_id: 1, task_local_id: "zepp-step", kind: "zepp-step", business_day: "2026-12-24", status: "failed", detail: "重试耗尽", trigger: "schedule", updated_at: now, acked_at: null },
    ],
  };
  await mount();
  await click("云端");
  const page = host.querySelector("#view-cloud")!;
  expect(page.textContent).toContain("近期异常 3 条");
  expect(page.textContent).toContain("云端作业 · 1 条异常");
  await action("#view-cloud", "全部忽略");
  expect(page.querySelector(".issue-board")).toBeNull();
  const ackCalls = calls("ack_app_cloud_issues");
  expect(ackCalls).toHaveLength(1);
  expect((ackCalls[0][1] as { items: { kind: string; id: string }[] }).items).toEqual([
    { kind: "run", id: "r1" },
    { kind: "run", id: "r2" },
    { kind: "job", id: "j1" },
  ]);
  await action("#view-cloud", "刷新云端");
  expect(page.querySelector(".issue-board")).toBeNull();
});

it("忽略记录按账号隔离，其他账号的忽略不影响当前账号", async () => {
  const email = "a@example.com";
  const now = Math.floor(Date.now() / 1000);
  localStorage.setItem(issueStorageKey("https://a.example", "other@example.com"), JSON.stringify({ run: ["r1"], job: [] }));
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: email, device_id: 1, last_sync: 123, origin: "https://a.example" });
  backend.cloudDashboard = {
    email, is_admin: false, tasks: [], devices: [], jobs: [],
    runs: [{ id: "r1", device_id: 1, task_local_id: "zepp-step", outcome: "failed", detail: "网络错误", trigger: "schedule", created_at: now }],
  };
  await mount();
  await click("云端");
  const page = host.querySelector("#view-cloud")!;
  expect(page.textContent).toContain("近期异常 1 条");
  await press(page.querySelector<HTMLButtonElement>('[data-dismiss-kind="run"][data-dismiss-id="r1"]'), "忽略");
  expect(page.querySelector(".issue-board")).toBeNull();
  expect(JSON.parse(localStorage.getItem(issueStorageKey("https://a.example", "other@example.com")) ?? "{}")).toEqual({ run: ["r1"], job: [] });
  expect(JSON.parse(localStorage.getItem(issueStorageKey("https://a.example", email)) ?? "{}")).toEqual({ run: ["r1"], job: [] });
});

it("超过 72 小时或已有更新成功记录的异常不占概览提醒", async () => {
  const email = "a@example.com";
  const now = Math.floor(Date.now() / 1000);
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: email, device_id: 1, last_sync: 123 });
  backend.cloudDashboard = {
    email, is_admin: false, tasks: [], devices: [], jobs: [],
    runs: [
      { id: "old", device_id: 1, task_local_id: "zepp-step", outcome: "failed", detail: "旧失败", trigger: "schedule", created_at: now - 73 * 3600 },
      { id: "recovered", device_id: 1, task_local_id: "zepp-step", outcome: "failed", detail: "已被覆盖", trigger: "schedule", created_at: now - 3600 },
      { id: "ok", device_id: 1, task_local_id: "zepp-step", outcome: "checked", detail: "成功", trigger: "schedule", created_at: now - 60 },
      { id: "fresh", device_id: 1, task_local_id: "other-task", outcome: "failed", detail: "新失败", trigger: "schedule", created_at: now - 30 },
    ],
  };
  await mount();
  await click("云端");
  const page = host.querySelector("#view-cloud")!;
  expect(page.textContent).toContain("近期异常 1 条");
  expect(page.textContent).toContain("新失败");
  expect(page.textContent).not.toContain("旧失败");
  expect(page.textContent).not.toContain("已被覆盖");
  await action("#view-cloud", "执行记录");
  expect(page.textContent).toContain("旧失败");
});
