import { describe, expect, it } from "vitest";
import { actionLabel, auditDetailLabel, cloudLabel, sourceLabel, triggerLabel, workerLabel } from "./labels";

describe("云端中文标签", () => {
  it("已知编码映射为中文，未知值原样返回", () => {
    expect(cloudLabel("checked-in")).toBe("签到成功");
    expect(cloudLabel("already-checked-in")).toBe("今天已签到");
    expect(cloudLabel("needs_auth")).toBe("需重新授权");
    expect(cloudLabel("brand-new")).toBe("brand-new");
    expect(triggerLabel("schedule")).toBe("定时");
    expect(triggerLabel("web")).toBe("网页手动");
    expect(triggerLabel("custom")).toBe("custom");
    expect(workerLabel("scheduler")).toBe("任务调度");
    expect(workerLabel("notify")).toBe("通知投递");
    expect(workerLabel("retention")).toBe("数据清理");
    expect(actionLabel("credential.upsert")).toBe("上传凭据");
    expect(actionLabel("tenant.join")).toBe("接受邀请注册");
    expect(actionLabel("unknown.action")).toBe("unknown.action");
    expect(sourceLabel("open")).toBe("开放注册");
    expect(sourceLabel("invite")).toBe("邀请注册");
    expect(sourceLabel("admin")).toBe("管理员创建");
    expect(sourceLabel("other")).toBe("other");
  });

  it("旧审计详情只翻译枚举，不碰邮箱和自由文本", () => {
    expect(auditDetailLabel("租户 5 → disabled")).toBe("租户 5 → 已封禁");
    expect(auditDetailLabel("注册方式 → open")).toBe("注册方式 → 开放注册");
    expect(auditDetailLabel("api.example.com 每日上限 200，paused")).toBe(
      "api.example.com 每日上限 200，已暂停",
    );
    expect(auditDetailLabel("zepp-account default 177***.com")).toBe("Zepp 账号 default 177***.com");
    expect(auditDetailLabel("邮箱验证后自助注册（free 套餐）")).toBe("邮箱验证后自助注册（免费套餐）");
    expect(auditDetailLabel("设备 1「办公室电脑」，连带撤销凭据 2 条")).toBe(
      "设备 1「办公室电脑」，连带撤销凭据 2 条",
    );
  });
});
