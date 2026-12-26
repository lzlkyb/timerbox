import { act } from "react";
import { expect, it, vi } from "vitest";
import type { AgentCloudAi, AgentSettingsView } from "../api";
// harness 必须先于 `../api` 求值：它负责把 Tauri 的 invoke 换成假的
import {
  aiDefaults, argsOf, backend, calls, click, cloudState, config, host, input, mount, press, settle, setupAppTest, withAiMode, type,
} from "./harness";
import { api } from "../api";
import { loadSafeHistory, saveSafeHistoryEntry } from "../agent/localPreferences";

setupAppTest();

/** 已连接的云端提供的官方 AI 服务 */
const OFFICIAL: AgentCloudAi = { model: "agnes-3.0-flash", dailyLimit: 300 };

function panelButton(text: string): HTMLButtonElement | undefined {
  return [...host.querySelectorAll<HTMLButtonElement>(".ai-panel button")].find((button) => button.textContent?.trim() === text);
}

function pressIn(text: string) {
  return press(panelButton(text), text);
}

function panelText(): string {
  return host.querySelector(".ai-panel")?.textContent ?? "";
}

function badgeText(): string | undefined {
  return host.querySelector(".ai-panel .cloud-badge")?.textContent;
}

function lastArgs(name: string): Record<string, unknown> | undefined {
  const all = calls(name);
  return all[all.length - 1]?.[1] as Record<string, unknown> | undefined;
}

/** 像用户那样选下拉项 */
async function choose(selector: string, value: string) {
  const select = host.querySelector<HTMLSelectElement>(selector);
  expect(select, `找不到下拉框：${selector}`).not.toBeNull();
  await act(async () => {
    select!.value = value;
    select!.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await settle();
}

/**
 * 打开设置页。`cloud` 是已连接的云端提供的官方服务；不给就是没连接。
 * 与后端一致：来源和模式由「有没有密钥、连没连云端」推出，不由测试随手填。
 */
async function openSettings(ai: Partial<AgentSettingsView> = {}, cloud: AgentCloudAi | null = null) {
  backend.aiCloud = cloud;
  backend.ai = withAiMode({ ...aiDefaults(), ...ai });
  await mount();
  await click("设置");
  await click("AI 与隐私");
  await act(async () => host.querySelector<HTMLElement>(".ai-panel summary")!.click());
}

it("没有可用模型时说明原因，不催用户去配密钥；保存密钥后输入框清空、页面上找不到密钥。配置过不等于连得上，先说已配置", async () => {
  await openSettings();
  expect(badgeText()).toBe("仅本地规则");
  expect(panelText()).toContain("还没连接云端账号，当前只用本地规则");
  expect(panelText()).toContain("连接云端账号后默认可用，不需要自己配置");
  expect(panelText()).toContain("自备密钥优先。");
  expect(panelText()).toContain("Agnes AI");
  expect(panelText()).toContain("Windows 系统凭据");
  // 默认预设不显示地址输入
  expect(host.querySelector("#ai-base-url")).toBeNull();

  await type(input("#ai-key"), "sk-secret-key-123");
  expect(lastArgs("set_window_dirty")).toEqual({ dirty: true });
  expect(panelButton("保存")?.disabled).toBe(false);
  await pressIn("保存");

  expect(argsOf("agent_set_api_key")).toEqual({ key: "sk-secret-key-123" });
  expect(input("#ai-key").value).toBe("");
  expect(host.textContent).not.toContain("sk-secret-key-123");
  expect(panelText()).toContain("已配置模型");
  expect(panelText()).not.toContain("已连接模型");
  expect(panelText()).not.toContain("当前只用本地规则");
  expect(panelText()).toContain("密钥已保存到系统凭据");
  expect(lastArgs("set_window_dirty")).toEqual({ dirty: false });
  // 返回给界面的设置里没有密钥字段
  const view = await api.agentGetSettings();
  expect(Object.keys(view).filter((key) => /key/i.test(key))).toEqual(["hasApiKey"]);
});

it("保存密钥失败时显示原因，输入框里的内容留着让用户重试", async () => {
  await openSettings();
  backend.aiKeyError = "写入系统凭据库失败：拒绝访问";
  await type(input("#ai-key"), "sk-retry-me");
  await pressIn("保存");
  const alert = host.querySelector('.ai-panel [role="alert"]');
  expect(alert?.textContent).toContain("拒绝访问");
  expect(input("#ai-key").value).toBe("sk-retry-me");
  expect(panelText()).not.toContain("密钥已保存");
  expect(badgeText()).toBe("仅本地规则");
  // 清掉失败原因再保存一次就成功
  backend.aiKeyError = undefined;
  await pressIn("保存");
  expect(host.querySelector('.ai-panel [role="alert"]')).toBeNull();
  expect(input("#ai-key").value).toBe("");
});

it("测试模型显示延迟、模型和工具模式；不支持原生工具调用时标出 JSON 模式", async () => {
  await openSettings({ hasApiKey: true, mode: "model", reason: "" });
  await pressIn("测试模型");
  const success = host.querySelector(".ai-panel .cloud-msg-success")?.textContent ?? "";
  expect(success).toContain("连接成功");
  expect(success).toContain("812 毫秒");
  expect(success).toContain("agnes-3.0-flash");
  expect(success).not.toContain("JSON");
  // 测试通过才说已连接；改了设置要重新测
  expect(host.querySelector(".ai-panel .cloud-badge")?.textContent).toBe("已连接模型");
  await choose("#ai-timeout", "60");
  expect(host.querySelector(".ai-panel .cloud-badge")?.textContent).toContain("未测试");

  backend.aiTest = { ok: true, latencyMs: 300, model: "local-model", toolMode: "json", message: "连接成功。这个服务不支持原生工具调用，已切换为 JSON 模式。" };
  await pressIn("测试模型");
  expect(host.querySelector(".ai-panel .cloud-msg-success")?.textContent).toContain("JSON 模式");
});

it("模型连不上时显示后端给的原因，不显示成功样式", async () => {
  await openSettings({ hasApiKey: true, mode: "model", reason: "" });
  backend.aiTest = { ok: false, message: "模型服务拒绝了密钥，请在设置里检查 API Key" };
  await pressIn("测试模型");
  expect(host.querySelector('.ai-panel [role="alert"]')?.textContent).toContain("拒绝了密钥");
  expect(host.querySelector(".ai-panel .cloud-msg-success")).toBeNull();
});

it("没有可用模型时不能测试模型", async () => {
  await openSettings();
  expect(panelButton("测试模型")?.disabled).toBe(true);
  // 有密钥或官方服务之后就能测：其余测试都是点它走过的
});

it("连接了云端账号、没填密钥：用的是官方 AI 服务，不用配置就能测试；关闭发送后退回本地规则", async () => {
  await openSettings({}, OFFICIAL);
  expect(badgeText()).toBe("官方 AI 服务 · 未测试");
  expect(panelText()).toContain("agnes-3.0-flash · 每天最多 300 次");
  expect(panelText()).toContain("经你的云端账号转发给模型服务");
  expect(panelText()).toContain("云端只在内存中转发，不保存对话内容");
  expect(panelText()).toContain("自备密钥优先。");
  expect(panelText()).not.toContain("当前只用本地规则");

  expect(panelButton("测试模型")?.disabled).toBe(false);
  await pressIn("测试模型");
  const success = host.querySelector(".ai-panel .cloud-msg-success")?.textContent ?? "";
  expect(success).toContain("连接成功");
  expect(success).toContain("经云端账号转发");
  expect(success).toContain("812 毫秒");
  expect(badgeText()).toBe("官方 AI 服务 · 已连接");

  // 官方服务同样受「允许发送任务描述」管：关了就什么都不发
  const toggle = input("#ai-allow-send");
  await act(async () => { toggle.click(); });
  await settle();
  expect(argsOf("agent_update_settings")).toEqual({ patch: { allowSend: false } });
  expect(badgeText()).toBe("仅本地规则");
  expect(panelText()).toContain("已关闭「允许发送任务描述」");
  expect(panelText()).not.toContain("官方 AI 服务");
  expect(panelButton("测试模型")?.disabled).toBe(true);
});

it("官方服务下填了自己的密钥就改用自己的，清除后回到官方服务；额度为 0 显示不限", async () => {
  await openSettings({}, { model: "cloud-model", dailyLimit: 0 });
  expect(panelText()).toContain("cloud-model · 每天次数不限");

  await type(input("#ai-key"), "sk-own-key");
  await pressIn("保存");
  expect(badgeText()).toBe("已配置模型 · 未测试");
  expect(panelText()).toContain("已配置，输入新密钥可更换。");
  expect(panelText()).not.toContain("官方 AI 服务");

  // 清除后什么都没填，回到官方服务
  await pressIn("清除");
  await click("取消");
  expect(calls("agent_clear_api_key")).toHaveLength(0);
  await pressIn("清除");
  await click("确认清除");
  expect(calls("agent_clear_api_key")).toHaveLength(1);
  expect(badgeText()).toBe("官方 AI 服务 · 未测试");
  expect(panelText()).toContain("官方 AI 服务");
});

it("官方服务连不上时显示后端给的原因，不显示成功样式", async () => {
  await openSettings({}, OFFICIAL);
  backend.aiTest = { ok: false, message: "这个账号今天的 AI 额度已用完（每天 300 次），明天再来" };
  await pressIn("测试模型");
  expect(host.querySelector('.ai-panel [role="alert"]')?.textContent).toContain("额度已用完");
  expect(host.querySelector(".ai-panel .cloud-msg-success")).toBeNull();
  expect(badgeText()).toBe("官方 AI 服务 · 未测试");
});

it("关闭「允许发送任务描述」后只用本地规则，提交的补丁只带改动的字段", async () => {
  await openSettings({ hasApiKey: true, mode: "model", reason: "" });
  const toggle = input("#ai-allow-send");
  expect(toggle.checked).toBe(true);
  await act(async () => { toggle.click(); });
  await settle();
  expect(argsOf("agent_update_settings")).toEqual({ patch: { allowSend: false } });
  expect(panelText()).toContain("仅本地规则");
  expect(panelText()).toContain("已关闭「允许发送任务描述」");
  // 密钥还在，但关闭了发送：状态是「仅本地规则」，不是「已配置模型」
  expect(badgeText()).toBe("仅本地规则");

  await choose("#ai-timeout", "60");
  expect(argsOf("agent_update_settings", 1)).toEqual({ patch: { timeoutSecs: 60 } });
});

it("自定义服务才显示地址与模型输入；后端拒绝的原因会显示；切回内置预设后地址恢复默认", async () => {
  await openSettings({ hasApiKey: true, mode: "model", reason: "" });
  await choose("#ai-preset", "custom");
  expect(argsOf("agent_update_settings")).toEqual({ patch: { preset: "custom" } });
  expect(input("#ai-base-url").value).toBe(aiDefaults().baseUrl);
  expect(input("#ai-base-url").labels?.[0].textContent).toBe("模型服务地址");
  expect(input("#ai-model").labels?.[0].textContent).toBe("模型名称");
  expect(panelButton("保存配置")?.getAttribute("aria-label")).toBe("保存服务地址与模型");
  expect(panelButton("保存配置")?.disabled).toBe(true);

  backend.aiPatchError = "模型服务地址必须使用 https（本机地址可以用 http）";
  await type(input("#ai-base-url"), "http://api.example.com/v1");
  await pressIn("保存配置");
  expect(host.querySelector('.ai-endpoint-row + [role="alert"]')?.textContent).toContain("必须使用 https");
  // 被拒绝的地址留在输入框里，方便改
  expect(input("#ai-base-url").value).toBe("http://api.example.com/v1");

  backend.aiPatchError = undefined;
  await type(input("#ai-base-url"), "http://127.0.0.1:11434/v1");
  await type(input("#ai-model"), "local-model");
  await pressIn("保存配置");
  expect(host.querySelector('.ai-endpoint-row + [role="status"]')?.textContent).toContain("已保存");
  // 被拒绝的那次保存也算一次调用
  expect(argsOf("agent_update_settings", 2)).toEqual({ patch: { baseUrl: "http://127.0.0.1:11434/v1", model: "local-model" } });
  expect(host.querySelector('.ai-panel [role="alert"]')).toBeNull();
  await type(input("#ai-model"), "new-draft");
  expect(host.querySelector('.ai-endpoint-row + [role="status"]')).toBeNull();

  await choose("#ai-preset", "agnes");
  expect(argsOf("agent_update_settings", 3)).toEqual({ patch: { preset: "agnes" } });
  expect(host.querySelector("#ai-base-url")).toBeNull();
  expect(host.querySelector("#ai-model")).toBeNull();
});

it("连云端走官方服务且会员有云端 AI 次数：设置页按会员档位说明，并提示自己填密钥不受限", async () => {
  // 已登录云端账号，看板里带着会员权益（Plus：每日 200 次）
  backend.config = config({ tasks: [] });
  backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "lin@example.com", device_id: 1 });
  backend.cloudDashboard = {
    email: "lin@example.com",
    is_admin: false,
    tasks: [],
    devices: [],
    runs: [],
    jobs: [],
    membership: {
      tier: "plus", name: "Plus", subtitle: "个人版", status: "active",
      current_period_end: Math.floor(Date.now() / 1000) + 20 * 86_400,
      subscription_tier: "plus", subscription_source: "purchase", subscription_source_ref: null,
      first_price_cents: null,
      first_purchase_used: true,
      auto_renew: false,
      membership_enabled: true,
      alipay_qr: null,
      entitlements: {
        cloud_tasks: 15, cloud_accounts: 20, devices: 3, daily_cloud_runs: 200,
        log_retention_days: 30, webhook: true, batch_create: true, ai_daily_limit: 200,
      },
      usage: {
        cloud_tasks: 0, cloud_accounts: 0, devices: 1,
        daily_cloud_runs: { used: 0, limit: 200, timezone: "Asia/Shanghai", reset_at: 1_800_000_000 },
      },
    } as never,
  };
  await openSettings({}, OFFICIAL);
  await settle();
  expect(panelText()).toContain("agnes-3.0-flash · 每天最多 200 次");
  expect(panelText()).toContain("次数按会员档位区分（Free 30 / Starter 80 / Plus 200 / Pro 400 / Max 800 次/日）");
  expect(panelText()).toContain("自己填密钥不受这个次数限制");
});

it("清除本机历史必须确认，取消保留原记录", async () => {
  saveSafeHistoryEntry({ at: Date.now(), tool: "task.run", outcome: "success" });
  await openSettings();
  expect(panelText()).toContain("执行任务成功");
  await pressIn("清除记录");
  await click("取消");
  expect(loadSafeHistory()).toHaveLength(1);
  await pressIn("清除记录");
  await click("确认清除");
  expect(loadSafeHistory()).toHaveLength(0);
  expect(panelButton("清除记录")?.disabled).toBe(true);
});

it("AI 操作记录在原处反馈失败，再次读取后显示记录并可收起", async () => {
  await openSettings();
  const audit = vi.spyOn(api, "agentAuditList").mockRejectedValueOnce(new Error("暂时不可用")).mockResolvedValueOnce([
    { time: "2026-12-21 10:00", tool: "task.create", event: "success", risk: "write", summary: "创建晨间任务" },
  ]);
  try {
    await pressIn("查看最近记录");
    expect(host.querySelector('[data-setting=history] + [role=alert]')?.textContent).toContain("暂时不可用");
    await pressIn("查看最近记录");
    expect(host.querySelector('.ai-panel [role=alert]')).toBeNull();
    expect(panelButton("收起记录")?.getAttribute("aria-expanded")).toBe("true");
    expect(host.querySelector("#ai-recent-records")?.textContent).toContain("创建晨间任务");
    await pressIn("收起记录");
    expect(host.querySelector("#ai-recent-records")).toBeNull();
  } finally { audit.mockRestore(); }
});

it("修改超时时间保留尚未保存的自定义模型草稿", async () => {
  await openSettings({ preset: "custom" });
  await type(input("#ai-base-url"), "https://example.test/v1");
  await type(input("#ai-model"), "draft-model");
  await choose("#ai-timeout", "60");
  expect(input("#ai-base-url").value).toBe("https://example.test/v1");
  expect(input("#ai-model").value).toBe("draft-model");
  expect(lastArgs("agent_update_settings")).toEqual({ patch: { timeoutSecs: 60 } });
});
