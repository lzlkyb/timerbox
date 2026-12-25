import { expect, it, vi } from "vitest";
import { activity } from "../activity";
import { backend, click, config, emit, host, input, mount, press, setupAppTest, signed, type, zepp } from "./harness";
import { api, type RunRecord } from "../api";

setupAppTest();
const day = "2026-01-01";
function receipt(id: string, account: string, remaining: number, date = day): RunRecord {
  const time = date + " 08:00:00";
  return { id, task_id: id, task_name: "WorkBuddy", time, trigger: "云端", success: 1, failed: 0, results: [],
    checkin: { ...signed, account, site: "WorkBuddy", template_id: "workbuddy-checkin", business_day: date,
      outcome: { code: "checked-in", receipt: "已确认" }, balance: { reward: { amount: 100, unit: "积分" }, credits: { remaining, at: time } } } };
}

it("回放按回执区分同名账号；移除任务后仍能直接定位原日志", async () => {
  backend.logs = [receipt("a", "工作号", 3260), receipt("b", "个人号", 1820, "2025-12-31")];
  await mount();
  await click("执行回放");
  const summary = () => host.querySelector(".replay-summary")?.textContent;
  expect(summary()).toContain("工作号");
  expect(summary()).toContain("3,260");
  await press(host.querySelector('button[aria-label="上一条"]'), "上一条");
  expect(summary()).toContain("个人号");
  expect(summary()).toContain("1,820");
  expect(summary()).not.toContain("3,260");
  expect(host.querySelector(".replay-links")?.textContent).not.toContain("查看任务");
  await click("本次明细");
  await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  expect(host.querySelector("#run-b details[open]")).toBeTruthy();
});

it("回放里同一回执只出现一次，系统消息不占用回放位置", async () => {
  const a = receipt("a", "工作号", 3260);
  backend.logs = [a, { ...a }, { ...a, id: "system", system_event: { level: "info", category: "同步", detail: "" } }];
  await mount();
  await click("执行回放");
  expect(host.querySelectorAll(".replay-point")).toHaveLength(1);
  expect(host.querySelector<HTMLButtonElement>('.replay-play')?.disabled).toBe(true);
});

it("清空日志后收到新回执，不会自动重开回放", async () => {
  backend.logs = [receipt("a", "工作号", 3260)];
  await mount();
  await click("执行回放");
  backend.logs = [];
  await emit("cloud-runs", null);
  expect(host.querySelector(".replay-summary")).toBeNull();
  backend.logs = [receipt("b", "个人号", 1820)];
  await emit("cloud-runs", null);
  expect(host.querySelector(".valley-enter")).toBeTruthy();
});

it("搜索光线选项可直接跳到山谷光线", async () => {
  await mount();
  await click("设置");
  await type(input('[aria-label="搜索设置"]'), "星夜");
  await click("搜索结果：山谷光线");
  expect(document.activeElement).toBe(host.querySelector("#sky"));
});

it("足迹跨年统计，排除系统事件、未确认和重复奖励", () => {
  const logs = [receipt("a", "工作号", 100), receipt("b", "工作号", 100), receipt("c", "个人号", 200),
    receipt("d", "工作号", 100, "2025-12-31"), receipt("e", "工作号", 100, "2025-12-25"),
    receipt("retry", "其他", 100), receipt("info", "系统", 0), receipt("skip", "其他", 100)];
  logs[5].checkin!.outcome = { code: "needs-verification", detail: "待核实" };
  logs[6].system_event = { level: "info", category: "连接恢复", detail: "" };
  logs[7].checkin!.outcome = { code: "skipped", reason: "跳过" };
  const report = activity(logs, day, 7);
  expect(report).toMatchObject({ done: 4, attention: 1, total: 6, cloud: 6, streak: 2, lifetime: 5 });
  expect(report.rewards.get("WorkBuddy · 积分")).toBe(300);
  expect(activity(logs, day, 30).rewards.get("WorkBuddy · 积分")).toBe(400);
});

it("跨时区补拉：执行次数按本地时间，签到奖励按业务日，重复回执只算一次", () => {
  const late = receipt("late", "工作号", 200, "2025-12-25");
  late.checkin!.business_day = "2025-12-26";
  const recent = receipt("recent", "工作号", 300);
  const report = activity([late, recent, recent], day, 7);
  expect(report.total).toBe(1);
  expect(report.rewards.get("WorkBuddy · 积分")).toBe(200);
});

it("不足一天的授权可以单独筛选，未知有效期不报异常", async () => {
  backend.config = config({ tasks: ["临期", "未知", "正常"].map(id => ({ ...zepp, id, name: id, kind: "daily-checkin", site: "workbuddy", cloud: false })) });
  const expiry = vi.spyOn(api, "workbuddyLoginState").mockImplementation(async id => id === "临期" ? 0 : id === "正常" ? 7 : null);
  try {
    await mount();
    await click("账号");
    expect(host.querySelector(".workspace-assets")?.textContent).toContain("不足 1 天或已到期");
    await click("只看异常");
    const entries = host.querySelectorAll(".workspace-assets details");
    expect(entries).toHaveLength(1);
    expect(entries[0].textContent).toContain("临期");
    await click("查看全部");
    expect(host.querySelectorAll(".workspace-assets details")).toHaveLength(3);
  } finally { expiry.mockRestore(); }
});

it("从账号页更新授权时预选点中的本地账号", async () => {
  backend.config = config({ tasks: ["a", "b"].map(id => ({ ...zepp, id, name: id, kind: "daily-checkin", site: "workbuddy", cloud: false })) });
  await mount();
  await click("账号");
  const entry = host.querySelectorAll<HTMLDetailsElement>(".workspace-assets details")[1];
  entry.open = true;
  await press([...entry.querySelectorAll("button")].find(b => b.textContent === "更新授权"), "更新授权");
  expect(host.querySelector<HTMLSelectElement>('select option[value="b"]:checked')).toBeTruthy();
});
