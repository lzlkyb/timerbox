import { describe, expect, it } from "vitest";
import { siteBrand } from "./sites";

describe("站点官方标识映射", () => {
  it("日常签到的站点与模板 id 都能拿到官方标识", () => {
    for (const id of ["workbuddy", "workbuddy-ai", "xingchi", "agentrouter", "agentrouter-claim", "jianzhile"]) {
      expect(siteBrand(id), id).not.toBeNull();
    }
    expect(siteBrand("agentrouter.daily-login")).not.toBeNull();
    expect(siteBrand("seekai.daily-checkin")).not.toBeNull();
    expect(siteBrand("jianzhile.assisted")).not.toBeNull();
  });

  it("刷步、Zepp 账号、Toter 与回执里的任务类型标识都有图标", () => {
    for (const id of ["zepp", "zepp-step", "xingchi-checkin", "workbuddy-ai-checkin", "agentrouter-claim-checkin", "jianzhile-checkin", "toter"]) {
      expect(siteBrand(id), id).not.toBeNull();
    }
  });

  it("WorkBuddy 两个版本与 AgentRouter 两种模式各共用视觉，AgentRouter 与简直了靠主色环区分", () => {
    expect(siteBrand("workbuddy")!.logo).toBe(siteBrand("workbuddy-ai")!.logo);
    expect(siteBrand("agentrouter")!.logo).toBe(siteBrand("agentrouter-claim")!.logo);
    // 两站官方 logo 字节相同，必须有不同的主色环，否则列表里分不出来
    expect(siteBrand("agentrouter")!.logo).toBe(siteBrand("jianzhile")!.logo);
    expect(siteBrand("agentrouter")!.ring).toBeTruthy();
    expect(siteBrand("jianzhile")!.ring).toBeTruthy();
    expect(siteBrand("agentrouter")!.ring).not.toBe(siteBrand("jianzhile")!.ring);
  });

  it("标识是内联 data URL，不依赖网络与页面 CSP", () => {
    expect(siteBrand("xingchi")!.logo.startsWith("data:image/svg+xml")).toBe(true);
    expect(siteBrand("zepp")!.logo.startsWith("data:image/png")).toBe(true);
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
