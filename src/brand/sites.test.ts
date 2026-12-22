import { describe, expect, it } from "vitest";
import { siteBrand } from "./sites";

describe("站点官方标识映射", () => {
  it("日常签到的站点与模板 id 都能拿到官方标识", () => {
    for (const id of ["workbuddy", "workbuddy-ai", "xingchi", "minimax", "modelscope", "agentrouter", "agentrouter-claim"]) {
      expect(siteBrand(id), id).not.toBeNull();
    }
    expect(siteBrand("agentrouter.daily-login")).not.toBeNull();
  });

  it("刷步、Zepp 账号、Toter 与回执里的任务类型标识都有图标", () => {
    for (const id of ["zepp", "zepp-step", "xingchi-checkin", "minimax-checkin", "modelscope-checkin", "workbuddy-ai-checkin", "agentrouter-claim-checkin", "toter"]) {
      expect(siteBrand(id), id).not.toBeNull();
    }
  });

  it("WorkBuddy 两个版本与 AgentRouter 两种模式各共用标识", () => {
    expect(siteBrand("workbuddy")!.logo).toBe(siteBrand("workbuddy-ai")!.logo);
    expect(siteBrand("agentrouter")!.logo).toBe(siteBrand("agentrouter-claim")!.logo);
    expect(siteBrand("agentrouter")!.ring).toBeUndefined();
  });

  it("已下线的站点不再有品牌标识", () => {
    for (const id of ["jianzhile", "jianzhile.assisted", "jianzhile-checkin", "seekai", "seekai.daily-checkin"]) {
      expect(siteBrand(id), id).toBeNull();
    }
  });

  it("标识是内联 data URL，不依赖网络与页面 CSP", () => {
    expect(siteBrand("xingchi")!.logo.startsWith("data:image/svg+xml")).toBe(true);
    expect(siteBrand("zepp")!.logo.startsWith("data:image/png")).toBe(true);
    expect(siteBrand("minimax")!.logo.startsWith("data:image/png")).toBe(true);
    expect(siteBrand("modelscope")!.logo.startsWith("data:image/png")).toBe(true);
  });

  it("未登记的站点返回 null，由界面回退到原有线条图标", () => {
    expect(siteBrand("anyrouter.top")).toBeNull();
    expect(siteBrand("anyrouter.daily-checkin")).toBeNull();
    expect(siteBrand("wong")).toBeNull();
    expect(siteBrand("custom:relay.example")).toBeNull();
    expect(siteBrand("")).toBeNull();
    expect(siteBrand(undefined)).toBeNull();
  });
});
