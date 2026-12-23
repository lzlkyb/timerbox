import { saveLocalPreferences } from "../agent/localPreferences";
import { act } from "react";
import { describe, expect, it, vi } from "vitest";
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
  it("切换动作时短暂保留并淡出上一组帧，避免整张精灵图硬切", async () => {
    await mount();
    const stage = host.querySelector<HTMLButtonElement>(".pet-stage")!;
    await act(async () => {
      stage.dispatchEvent(new MouseEvent("mouseover", { bubbles: true, relatedTarget: document.body }));
    });
    await settle();

    expect(stage.dataset.clip).toBe("look");
    expect(stage.querySelector(".pet-body-frame.is-exiting")).not.toBeNull();
    expect(stage.querySelectorAll(".pet-body-frame")).toHaveLength(2);
  });

  it("高风险删除首次确认后保留计划并要求第二次确认", async () => {
    const deletePlan: AgentPlan = {
      ...plan, id: "plan-delete", tool: "task.delete", risk: "high",
      goal: "删除「刷步」", target: "刷步", confirmationStep: 0,
      changes: [{ field: "delete", label: "将删除", before: "刷步", after: "刷步 · 已启用 · 08:30", source: "user" }],
      impact: "不可撤销，需要连续确认两次", args: { taskRef: "刷步", taskId: zepp.id },
    };
    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "请检查删除计划。", plan: deletePlan };
    await mount();
    const panel = await openAgent();
    await type(input(".agent-compose input"), "删除刷步");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    let finishFirst!: (turn: AgentTurn) => void;
    backend.aiConfirm = new Promise<AgentTurn>(resolve => { finishFirst = resolve; });
    await press([...panel.querySelectorAll<HTMLButtonElement>(".agent-plan-card button")].find(button => button.textContent?.includes("确认删除")), "确认删除");
    backend.aiConfirmTurn = { mode: "local", outcome: "awaiting_confirm", reply: "请再次确认。", plan: { ...deletePlan, confirmationStep: 1 } };
    await act(async () => { finishFirst(backend.aiConfirmTurn!); });
    backend.aiConfirm = undefined;
    await settle();
    expect(panel.querySelector(".agent-plan-card")?.textContent).toContain("再次确认删除");
    await press([...panel.querySelectorAll<HTMLButtonElement>(".agent-plan-card button")].find(button => button.textContent?.includes("再次确认删除")), "再次确认删除");
    expect(calls("agent_confirm")).toHaveLength(2);
  });

  it("计划页把角色锚在概览卡右上，其他页面默认只留侧栏入口", async () => {
    await mount();
    expect(host.querySelector("#view-plan .schedule-pet-anchor .pet-stage.is-anchored")).not.toBeNull();
    expect(host.querySelector(".pet-stage.is-floating")).toBeNull();

    await click("账号");
    expect(host.querySelector("#view-accounts")?.hasAttribute("hidden")).toBe(false);
    expect(host.querySelector(".pet-stage.is-floating")).toBeNull();
    expect(host.querySelector(".sidebar-ai")).not.toBeNull();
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

  it("社交短句也调用对话运行时，并在这一轮标明模型来源", async () => {
    backend.aiTurn = { mode: "model", model: "agnes-3.0-flash", outcome: "answered", reply: "不客气呀。" };
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "谢谢你！");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");

    expect(calls("agent_send")).toHaveLength(1);
    expect(argsOf("agent_send").text).toBe("谢谢你！");
    expect(panel.querySelector(".agent-reply-source")?.textContent).toBe("模型 · agnes-3.0-flash");
  });

  it("模型不可用时清楚标明本地规则降级及原因", async () => {
    backend.aiTurn = { mode: "local", outcome: "answered", reply: "今天有 3 项任务。", notice: "模型暂时不可用（连接超时），这次用本地规则处理。" };
    await mount();
    const panel = await openAgent();

    await type(input(".agent-compose input"), "看看今天的安排");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");

    expect(panel.querySelector(".agent-reply-source")?.textContent).toBe("本地规则 · 模型不可用");
    expect(panel.querySelector(".agent-message-assistant .agent-bubble")?.textContent).toContain("连接超时");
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

  it("计划页默认只在顶栏显示待处理，开启主动提醒后空闲 8 秒才出现气泡", async () => {
    backend.config = config({ accounts: [], tasks: [zepp] });
    await mount();
    expect(host.querySelector(".pending-entry")?.textContent).toContain("待处理 1");
    expect(host.querySelector(".pet-speech.is-on")).toBeNull();
    vi.useFakeTimers();
    await act(async () => {
      window.dispatchEvent(new Event("pointerdown"));
      saveLocalPreferences({ proactiveReminders: true });
    });
    await act(async () => { vi.advanceTimersByTime(7999); });
    expect(host.querySelector(".pet-speech.is-on")).toBeNull();
    await act(async () => { vi.advanceTimersByTime(1); });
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

  it("修改计划卡可编辑现有任务字段并重新预览", async () => {
    const updatePlan: AgentPlan = {
      ...plan,
      id: "plan-edit-update",
      tool: "task.update",
      risk: "reversible",
      goal: "修改「刷步」的执行时间",
      target: "刷步",
      changes: [{ field: "times", label: "执行时间", before: "08:30", after: "10:00", source: "user" }],
      args: { taskRef: "刷步", taskId: zepp.id, times: ["10:00"] },
      editable: { name: "刷步", accountRefs: ["账号1"], times: ["10:00"], weekdays: [1, 2, 3, 4, 5], jitterMins: 10 },
    };
    backend.aiTurn = { mode: "local", outcome: "awaiting_confirm", reply: "计划已整理好，请确认。", plan: updatePlan };
    backend.aiPreview = { ...updatePlan, editable: { ...updatePlan.editable!, times: ["10:30"] } };
    await mount();
    const panel = await openAgent();
    await type(input(".agent-compose input"), "把刷步改到 10 点");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");

    const timeInput = panel.querySelector<HTMLInputElement>('.agent-plan-card input[aria-label="执行时间 1"]')!;
    expect(timeInput.value).toBe("10:00");
    await type(timeInput, "10:30");
    expect(calls("agent_preview")).toHaveLength(1);
    expect(argsOf("agent_preview").args).toMatchObject({ taskRef: "刷步", taskId: zepp.id, times: ["10:30"] });
  });

  it("执行记录结果行可以直达并定位日志详情", async () => {
    backend.logs = [{
      id: "run-ai-result", time: "09:00", trigger: "手动", task_id: zepp.id, task_name: zepp.name,
      results: [], success: 1, failed: 0,
    }];
    backend.aiTurn = {
      mode: "local", outcome: "answered", reply: "最近执行记录如下。", results: [{
        tool: "run.list", title: "最近执行记录", fetchedAt: "09:01", rows: [{
          id: "run-ai-result", title: "刷步任务 · 主账号成功", subtitle: "09:00 · 手动", value: "成功 1 · 失败 0",
          action: { page: "logs", id: "run-ai-result" },
        }],
      }],
    };
    await mount();
    const panel = await openAgent();
    await type(input(".agent-compose input"), "看看最近执行记录");
    await press(panel.querySelector<HTMLButtonElement>('.agent-compose button[type="submit"]'), "发送");
    await press(panel.querySelector<HTMLButtonElement>(".agent-task-row"), "查看执行记录");

    expect(host.querySelector("#view-logs")?.hasAttribute("hidden")).toBe(false);
    expect(document.getElementById("run-run-ai-result")).not.toBeNull();
    expect(host.querySelector(".agent-panel")).toBeNull();
  });
});

describe("盒仔玥玥的位置：按页默认落点、拖动记忆与复位", () => {
  /** 真实指针事件：按下 → 平移 → 抬起。window 上冒泡，PetStage 在 window 上监听移动与松手 */
  async function dragStage(stage: HTMLElement, from: { x: number; y: number }, to: { x: number; y: number }, steps = 3) {
    const fire = (type: string, x: number, y: number, target: EventTarget) => {
      const event = new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 7, button: 0, pointerType: "mouse" });
      target.dispatchEvent(event);
    };
    await act(async () => {
      fire("pointerdown", from.x, from.y, stage);
      for (let i = 1; i <= steps; i++) {
        fire("pointermove", from.x + ((to.x - from.x) * i) / steps, from.y + ((to.y - from.y) * i) / steps, window);
      }
      fire("pointerup", to.x, to.y, window);
    });
    await settle();
  }

  it("非计划页默认落在右下角：不再用固定右上方的老位置", async () => {
    saveLocalPreferences({ floatingPet: true });
    await mount();
    await click("账号");
    const stage = host.querySelector<HTMLElement>(".pet-stage.is-floating");
    expect(stage, "账号页应把角色换成悬浮舞台").not.toBeNull();
    // jsdom 里视口 1024×768、顶栏/页脚高度为 0：默认点在右下角留 8px
    const left = parseFloat(stage!.style.left);
    const top = parseFloat(stage!.style.top);
    expect(left).toBe(1024 - 8 - 240);
    expect(top).toBe(768 - 8 - 186);
    // 悬浮舞台带拖动提示，说明可以按页换位置
    expect(stage!.getAttribute("title")).toContain("拖动");
  });

  it("拖过 4px 才算拖动：松手只记位置、不打开会话；没动够仍按点击开面板", async () => {
    saveLocalPreferences({ floatingPet: true });
    await mount();
    await click("账号");
    const stage = host.querySelector<HTMLElement>(".pet-stage.is-floating")!;
    const before = { left: parseFloat(stage.style.left), top: parseFloat(stage.style.top) };

    // 先动 2px（小于阈值）松手：不算拖动，点击照旧打开面板
    await dragStage(stage, { x: 600, y: 600 }, { x: 602, y: 600 });
    expect(stage.style.left).toBe(before.left + "px");
    expect(localStorage.getItem("timerbox.pet.spot.v1")).toBeNull();
    await press(stage as HTMLButtonElement, "盒仔玥玥");
    await wait(480);
    expect(host.querySelector(".agent-panel"), "没动够阈值的按下仍应打开面板").not.toBeNull();
    await press(host.querySelector<HTMLButtonElement>('.agent-panel button[aria-label="关闭盒仔玥玥"]'), "关闭盒仔玥玥");
    await wait(20);

    // 再拖到左上：位置变了、写了记忆、面板没有打开
    await dragStage(stage, { x: 600, y: 600 }, { x: 300, y: 260 });
    expect(parseFloat(stage.style.left)).toBeLessThan(before.left);
    expect(parseFloat(stage.style.top)).toBeLessThan(before.top);
    expect(host.querySelector(".agent-panel"), "拖动松手不应顺带打开面板").toBeNull();
    const saved = JSON.parse(localStorage.getItem("timerbox.pet.spot.v1") ?? "{}");
    expect(saved.accounts).toEqual({ x: parseFloat(stage.style.left), y: parseFloat(stage.style.top) });
  });

  it("位置按页独立记忆：账号页拖过的位置不会带到日志页，切回来还在", async () => {
    saveLocalPreferences({ floatingPet: true });
    await mount();
    await click("账号");
    const accounts = host.querySelector<HTMLElement>(".pet-stage.is-floating")!;
    await dragStage(accounts, { x: 600, y: 600 }, { x: 260, y: 240 });
    const movedLeft = parseFloat(accounts.style.left);
    const movedTop = parseFloat(accounts.style.top);
    expect(movedLeft).toBeLessThan(700);

    await click("执行日志");
    const logs = host.querySelector<HTMLElement>(".pet-stage.is-floating")!;
    expect(parseFloat(logs.style.left)).toBeGreaterThan(movedLeft + 100);
    expect(parseFloat(logs.style.top)).toBeGreaterThan(movedTop + 100);

    await click("账号");
    const back = host.querySelector<HTMLElement>(".pet-stage.is-floating")!;
    expect(parseFloat(back.style.left)).toBe(movedLeft);
    expect(parseFloat(back.style.top)).toBe(movedTop);
    expect(JSON.parse(localStorage.getItem("timerbox.pet.spot.v1") ?? "{}")).toEqual({
      accounts: { x: movedLeft, y: movedTop },
    });
  });

  it("计划页默认仍锚在概览卡插槽里；拖过之后才改成按坐标悬浮", async () => {
    saveLocalPreferences({ floatingPet: true });
    await mount();
    expect(host.querySelector("#view-plan .schedule-pet-anchor .pet-stage.is-anchored")).not.toBeNull();

    const stage = host.querySelector<HTMLElement>("#view-plan .schedule-pet-anchor .pet-stage")!;
    await dragStage(stage, { x: 500, y: 300 }, { x: 240, y: 200 });
    expect(stage.className).toContain("is-floating");
    expect(stage.className).not.toContain("is-anchored");
    const saved = JSON.parse(localStorage.getItem("timerbox.pet.spot.v1") ?? "{}");
    expect(saved.plan).toBeDefined();
  });

  it("设置 → AI 管家显示已自定义页数，点「恢复默认位置」清掉记忆并回到默认落点", async () => {
    saveLocalPreferences({ floatingPet: true });
    await mount();
    await click("账号");
    const accounts = host.querySelector<HTMLElement>(".pet-stage.is-floating")!;
    await dragStage(accounts, { x: 600, y: 600 }, { x: 260, y: 240 });
    expect(localStorage.getItem("timerbox.pet.spot.v1")).not.toBeNull();

    await click("设置");
    await click("盒仔玥玥");
    const settings = host.querySelector<HTMLElement>("#view-settings")!;
    const resetButton = [...settings.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("恢复默认位置"));
    expect(resetButton, "设置页应有「恢复默认位置」按钮").toBeDefined();
    expect(settings.textContent).toContain("已自定义 1 个页面");

    await press(resetButton, "恢复默认位置");
    expect(localStorage.getItem("timerbox.pet.spot.v1")).toBeNull();
    expect(settings.textContent).toContain("当前都是默认位置");

    await click("返回工作区");
    const restored = host.querySelector<HTMLElement>(".pet-stage.is-floating")!;
    expect(parseFloat(restored.style.left)).toBe(1024 - 8 - 240);
    expect(parseFloat(restored.style.top)).toBe(768 - 8 - 186);
  });
});
