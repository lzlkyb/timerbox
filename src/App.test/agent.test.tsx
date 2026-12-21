import { act } from "react";
import { describe, expect, it } from "vitest";
import type { AgentPlan, AgentTurn } from "../api";
import {
  argsOf, backend, calls, click, config, emit, host, input, mount, press, settle, setupAppTest, type, zepp,
} from "./harness";

setupAppTest();

/** 等真实计时器走过「先招手再开面板」的 420ms */
async function wait(ms: number) {
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
  await settle();
}

async function openAgent() {
  const stage = host.querySelector<HTMLButtonElement>(".pet-stage");
  expect(stage, "页面上没有盒仔玥玥的角色舞台").not.toBeNull();
  await press(stage, "盒仔玥玥");
  await wait(460);
  const panel = host.querySelector<HTMLElement>(".agent-panel");
  expect(panel, "点了角色后应打开会话面板").not.toBeNull();
  return panel!;
}

const plan: AgentPlan = {
  id: "plan-1",
  tool: "task.create",
  risk: "write",
  goal: "创建一个刷步任务",
  target: "",
  location: "本机",
  changes: [
    { field: "name", label: "任务名称", after: "晨间刷步", source: "user" },
    { field: "times", label: "执行时间", after: "09:00", source: "user" },
    { field: "weekdays", label: "重复", after: "周一至周五", source: "user" },
  ],
  missing: [],
  issues: [],
  impact: "会新增一项任务，并在设定的时间执行",
  args: { name: "晨间刷步", accountRefs: ["账号1"], times: ["09:00"], weekdays: [1, 2, 3, 4, 5], jitterMins: 10, inferred: [] },
};

describe("盒仔玥玥接入正式应用", () => {
  it("计划页把角色锚在概览卡右上，切到别的页面改成悬浮舞台", async () => {
    await mount();
    expect(host.querySelector("#view-plan .schedule-pet-anchor .pet-stage.is-anchored")).not.toBeNull();
    expect(host.querySelector(".pet-stage.is-floating")).toBeNull();

    await click("账号");
    expect(host.querySelector("#view-accounts")?.hasAttribute("hidden")).toBe(false);
    expect(host.querySelector(".pet-stage.is-floating")).not.toBeNull();
    // 计划页的锚定舞台留在被隐藏的计划页里，不跟着显示
    expect(host.querySelector("#view-plan")?.hasAttribute("hidden")).toBe(true);

    await click("计划");
    expect(host.querySelector("#view-plan .schedule-pet-anchor .pet-stage.is-anchored")).not.toBeNull();
  });

  it("打开面板会读一次 AI 设置；查询走真实运行时命令，结果卡能跳回任务", async () => {
    await mount();
    const panel = await openAgent();
    expect(calls("agent_get_settings").length).toBeGreaterThan(0);
    expect(panel.querySelector(".agent-context")?.textContent).toContain("正在查看：任务计划");
    expect(panel.querySelector(".agent-compose-meta")?.textContent).toContain("本地规则");

    await type(input(".agent-compose input"), "看看今天的执行安排");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");

    expect(argsOf("agent_send")).toMatchObject({ text: "看看今天的执行安排", page: "plan" });
    expect(typeof argsOf("agent_send").sessionId).toBe("string");
    expect(panel.querySelector(".agent-state-bar")?.textContent).toContain("已读取当前工作区");
    expect(panel.querySelector(".agent-result-card")?.textContent).toContain("今天的任务");

    await press(panel.querySelector<HTMLButtonElement>(".agent-task-row"), "打开任务");
    expect(host.querySelector(".agent-panel")).toBeNull();
    expect(host.querySelector("#view-plan")?.hasAttribute("hidden")).toBe(false);
  });

  it("计划卡里改字段会重新校验，确认后按步骤执行并刷新工作区", async () => {
    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "计划已整理好，请确认。", plan };
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "创建一个刷步任务");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    expect(panel.querySelector(".agent-plan-card")?.textContent).toContain("创建一个刷步任务");
    expect(panel.querySelector(".agent-state-line")?.textContent).toContain("计划已整理好，等你确认");

    // 改任务名：每次修改都交给运行时重新校验
    const nameInput = panel.querySelector<HTMLInputElement>('.agent-plan-card input[aria-label="任务名称"]')!;
    expect(nameInput.value).toBe("晨间刷步");
    await type(nameInput, "晚间刷步");
    expect(calls("agent_preview")).toHaveLength(1);
    expect(argsOf("agent_preview")).toMatchObject({ planId: "plan-1" });
    expect((argsOf("agent_preview").args as { name: string }).name).toBe("晚间刷步");

    const configCallsBefore = calls("get_config").length;
    await press([...panel.querySelectorAll<HTMLButtonElement>(".agent-plan-card button")].find((b) => b.textContent?.includes("确认并启用")), "确认并启用");
    expect(argsOf("agent_confirm")).toEqual({ planId: "plan-1" });
    // 确认后先看到四步进度，返回后以真实结果为准
    expect(panel.querySelector(".agent-stepper")?.textContent).toContain("保存任务");
    expect(panel.querySelector(".agent-state-line")?.textContent).toContain("已完成 · 结果已核对");
    expect(panel.querySelector(".agent-result-card")?.textContent).toContain("任务已创建");
    // 保存任务后外壳重新读配置，任务列表跟着更新
    expect(calls("get_config").length).toBeGreaterThan(configCallsBefore);
  });

  it("等待回复时显示后端推送的过程提示，可以点「停」让这一轮停下", async () => {
    let finish!: (turn: AgentTurn) => void;
    backend.aiSend = new Promise<AgentTurn>((resolve) => { finish = resolve; });
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "看看今天的执行安排");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    expect(panel.querySelector(".agent-state-line")?.textContent).toContain("正在理解你说的话");

    await emit("agent-progress", { step: "reading", tool: "task.list" });
    expect(panel.querySelector(".agent-state-line")?.textContent).toContain("正在读取：任务列表");

    await press(panel.querySelector<HTMLButtonElement>('button[aria-label="停下这一轮"]'), "停");
    expect(argsOf("agent_stop")).toMatchObject({ sessionId: argsOf("agent_send").sessionId });

    await act(async () => { finish({ mode: "local", outcome: "answered", reply: "看完了。" }); });
    await settle();
    expect(panel.querySelector(".agent-state-line")?.textContent).not.toContain("正在读取");
    expect(panel.querySelector(".agent-body")?.textContent).toContain("看完了。");
  });

  it("模型可用时副标题写明模型名；「模型设置」跳到设置页的 AI 管家", async () => {
    backend.aiCloud = { model: "agnes-3.0-flash", dailyLimit: 300 };
    await mount();
    const panel = await openAgent();
    expect(panel.querySelector(".agent-compose-meta")?.textContent).toContain("模型服务 · agnes-3.0-flash");

    const settings = [...panel.querySelectorAll<HTMLButtonElement>(".agent-compose-meta button")].find((b) => b.textContent === "模型设置")!;
    await press(settings, "模型设置");
    expect(host.querySelector(".agent-panel")).toBeNull();
    expect(host.querySelector("#view-settings")?.hasAttribute("hidden")).toBe(false);
    expect(document.activeElement?.classList.contains("ai-panel")).toBe(true);
  });

  it("流式回复边生成边显示，云端应答带回额度时显示今日剩余次数", async () => {
    let finish!: (turn: AgentTurn) => void;
    backend.aiSend = new Promise<AgentTurn>((resolve) => { finish = resolve; });
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "帮我总结今天");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    await emit("agent-progress", { step: "delta", text: "今天有" });
    expect(panel.querySelector(".agent-state-line")?.textContent).toContain("正在回复");
    expect(panel.querySelector(".agent-streaming")?.textContent).toContain("今天有");
    await emit("agent-progress", { step: "delta", text: " 3 项任务" });
    expect(panel.querySelector(".agent-streaming")?.textContent).toContain("今天有 3 项任务");

    await act(async () => {
      finish({
        mode: "model",
        model: "agnes-3.0-flash",
        outcome: "answered",
        reply: "今天有 3 项任务，下一项 08:30 执行。",
        quota: { limit: 300, remaining: 41 },
      });
    });
    await settle();
    expect(panel.querySelector(".agent-streaming")).toBeNull();
    expect(panel.querySelector(".agent-body")?.textContent).toContain("今天有 3 项任务，下一项 08:30 执行。");
    expect(panel.querySelector(".agent-quota")?.textContent).toContain("云端今日剩余 41 / 300 次");
  });

  it("计划页有待处理事项时角色旁出现气泡，提醒但不自动打开面板", async () => {
    backend.config = config({ accounts: [], tasks: [zepp] });
    await mount();
    const speech = host.querySelector(".pet-speech.is-on");
    expect(speech?.textContent).toContain("「刷步」账号不可用");
    expect(host.querySelector(".agent-panel")).toBeNull();
  });

  it("后端跑任务时角色进入执行中，结果回来按成败庆祝或担心；错误提示也会触发关心", async () => {
    await mount();
    await emit("run-start", {});
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).toBe("executing");

    await emit("run-complete", { task_id: "zepp-step", task_name: "刷步", trigger: "手动", success: 0, failed: 1, results: [] });
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).toBe("concern");

    await emit("run-start", {});
    await emit("run-complete", { task_id: "zepp-step", task_name: "刷步", trigger: "手动", success: 1, failed: 0, results: [] });
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).toBe("success");
  });

  it("计划到点过期：卡片置灰不能再确认，角色松开「等你确认」", async () => {
    const expiring: AgentPlan = { ...plan, expiresAt: Math.floor(Date.now() / 1000) + 3 };
    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "计划已整理好，请确认。", plan: expiring };
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "创建一个刷步任务");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    const card = panel.querySelector(".agent-plan-card");
    expect(card?.getAttribute("data-phase")).toBe("open");
    expect(card?.textContent).toContain("秒内有效");
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).toBe("waitConfirm");

    // 等到有效期真正走完再断言
    const left = expiring.expiresAt! * 1000 - Date.now();
    await wait(Math.max(0, left) + 400);
    expect(panel.querySelector(".agent-plan-card")?.getAttribute("data-phase")).toBe("expired");
    expect(panel.querySelector(".agent-plan-card")?.textContent).toContain("计划已过期");
    expect(panel.querySelector(".agent-plan-card")?.querySelector(".agent-plan-actions")).toBeNull();
    expect(panel.querySelector(".agent-state-line")?.textContent).toContain("计划已过期");
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).not.toBe("waitConfirm");
  });

  it("确认执行中遮罩和 Esc 都关不掉面板，结果回来后可以正常关闭", async () => {
    let finish!: (turn: AgentTurn) => void;
    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "计划已整理好，请确认。", plan };
    backend.aiConfirm = new Promise<AgentTurn>((resolve) => { finish = resolve; });
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "创建一个刷步任务");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    await press([...panel.querySelectorAll<HTMLButtonElement>(".agent-plan-card button")].find((b) => b.textContent?.includes("确认并启用")), "确认并启用");
    expect(calls("agent_confirm")).toHaveLength(1);

    await act(async () => { host.querySelector<HTMLElement>(".agent-overlay")!.click(); });
    await settle();
    expect(host.querySelector(".agent-panel")).not.toBeNull();
    await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    await settle();
    expect(host.querySelector(".agent-panel")).not.toBeNull();

    await act(async () => {
      finish({
        mode: "local",
        outcome: "success",
        reply: "已创建并启用任务。",
        results: [{ tool: "task.create", title: "任务已创建", fetchedAt: "09:00", rows: [] }],
      });
    });
    await settle();
    await act(async () => { host.querySelector<HTMLElement>(".agent-overlay")!.click(); });
    await settle();
    expect(host.querySelector(".agent-panel")).toBeNull();
  });

  it("关掉面板就松开「需要处理」，首页角色不会一直停在担心上", async () => {
    backend.aiTurn = {
      mode: "local",
      outcome: "answered",
      reply: "有两项任务需要处理。",
      results: [{
        tool: "task.list",
        title: "需要处理的任务",
        fetchedAt: "09:00",
        rows: [{ id: zepp.id, title: zepp.name, value: "已停用", subtitle: "账号不可用", tone: "danger" }],
      }],
    };
    await mount();
    const panel = await openAgent();
    await type(input(".agent-compose input"), "看看今天的执行安排");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).toBe("concern");

    await press(panel.querySelector<HTMLButtonElement>('button[aria-label="关闭盒仔玥玥"]'), "关闭");
    await wait(50);
    expect(host.querySelector(".agent-panel")).toBeNull();
    expect(host.querySelector(".pet-stage")?.getAttribute("data-state")).not.toBe("concern");
  });

  it("修改成功后给出撤销按钮，点它把撤销请求交给玥玥；撤销计划本身不再给撤销", async () => {
    const updatePlan: AgentPlan = {
      ...plan,
      id: "plan-update",
      tool: "task.update",
      risk: "reversible",
      goal: "修改「刷步」的执行时间",
      target: "刷步",
      changes: [{ field: "times", label: "执行时间", before: "08:30", after: "10:00", source: "user" }],
      args: { taskRef: "刷步", taskId: zepp.id, times: ["10:00"] },
    };
    const undoPlan: AgentPlan = { ...updatePlan, id: "plan-undo", goal: "撤销对「刷步」的上一次修改", changes: [], args: { taskRef: "刷步", taskId: zepp.id, times: ["08:30"] } };
    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "计划已整理好，请确认。", plan: updatePlan };
    await mount();
    const panel = await openAgent();
    await type(input(".agent-compose input"), "把刷步改到 10 点");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    await press([...panel.querySelectorAll<HTMLButtonElement>(".agent-plan-card button")].find((b) => b.textContent?.includes("确认修改")), "确认修改");

    const undoButton = [...panel.querySelectorAll<HTMLButtonElement>(".agent-undo button")].find((b) => b.textContent?.includes("撤销这次修改"));
    expect(undoButton).toBeDefined();
    expect(calls("agent_confirm")).toHaveLength(1);

    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "我按上次修改前的设置整理了一份撤销计划，请确认后才会改回去。", plan: undoPlan };
    await press(undoButton, "撤销这次修改");
    expect(argsOf("agent_send", 1).text).toBe("撤销上一次修改");
    const cards = [...panel.querySelectorAll<HTMLElement>(".agent-plan-card")];
    const undoCard = cards[cards.length - 1];
    expect(undoCard.textContent).toContain("撤销对「刷步」的上一次修改");

    await press([...undoCard.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("确认修改")), "确认修改");
    // 只有正常修改留下撤销按钮；撤销计划本身成功不再冒出新的撤销入口
    expect(panel.querySelectorAll(".agent-undo button")).toHaveLength(1);
  });
});
