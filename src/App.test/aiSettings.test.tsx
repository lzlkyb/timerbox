import { act } from "react";
import { expect, it } from "vitest";
import type { AgentSettingsView } from "../api";
// harness 必须先于 `../api` 求值：它负责把 Tauri 的 invoke 换成假的
import { aiDefaults, argsOf, backend, calls, click, host, input, mount, press, settle, setupAppTest, type } from "./harness";
import { api } from "../api";

setupAppTest();

function panelButton(text: string): HTMLButtonElement | undefined {
  return [...host.querySelectorAll<HTMLButtonElement>(".ai-panel button")].find((button) => button.textContent?.trim() === text);
}

function pressIn(text: string) {
  return press(panelButton(text), text);
}

function panelText(): string {
  return host.querySelector(".ai-panel")?.textContent ?? "";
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

async function openSettings(ai: Partial<AgentSettingsView> = {}) {
  backend.ai = ai;
  await mount();
  await click("设置");
}

it("没配密钥时提示需要配置；保存后输入框清空、页面上找不到密钥。配置过不等于连得上，先说已配置", async () => {
  await openSettings();
  expect(panelText()).toContain("需要配置密钥");
  expect(panelText()).toContain("需要配置密钥：当前只用本地规则");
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
  expect(panelText()).toContain("需要配置密钥");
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

it("没配密钥时不能测试模型", async () => {
  await openSettings();
  expect(panelButton("测试模型")?.disabled).toBe(true);
  // 配了密钥之后就能测：上面两个测试都是点它走过的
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
  // 密钥还在：状态是「仅本地规则」而不是「需要配置密钥」
  expect(host.querySelector(".ai-panel .cloud-badge")?.textContent).toBe("仅本地规则");

  await choose("#ai-timeout", "60");
  expect(argsOf("agent_update_settings", 1)).toEqual({ patch: { timeoutSecs: 60 } });
});

it("自定义服务才显示地址与模型输入；后端拒绝的原因会显示；切回内置预设后地址恢复默认", async () => {
  await openSettings({ hasApiKey: true, mode: "model", reason: "" });
  await choose("#ai-preset", "custom");
  expect(argsOf("agent_update_settings")).toEqual({ patch: { preset: "custom" } });
  expect(input("#ai-base-url").value).toBe(aiDefaults().baseUrl);
  expect(panelButton("保存")?.disabled).toBe(true);

  backend.aiPatchError = "模型服务地址必须使用 https（本机地址可以用 http）";
  await type(input("#ai-base-url"), "http://api.example.com/v1");
  await pressIn("保存");
  expect(host.querySelector('.ai-panel [role="alert"]')?.textContent).toContain("必须使用 https");
  // 被拒绝的地址留在输入框里，方便改
  expect(input("#ai-base-url").value).toBe("http://api.example.com/v1");

  backend.aiPatchError = undefined;
  await type(input("#ai-base-url"), "http://127.0.0.1:11434/v1");
  await type(input("#ai-model"), "local-model");
  await pressIn("保存");
  // 被拒绝的那次保存也算一次调用
  expect(argsOf("agent_update_settings", 2)).toEqual({ patch: { baseUrl: "http://127.0.0.1:11434/v1", model: "local-model" } });
  expect(host.querySelector('.ai-panel [role="alert"]')).toBeNull();

  await choose("#ai-preset", "agnes");
  expect(argsOf("agent_update_settings", 3)).toEqual({ patch: { preset: "agnes" } });
  expect(host.querySelector("#ai-base-url")).toBeNull();
  expect(host.querySelector("#ai-model")).toBeNull();
});
