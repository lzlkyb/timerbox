import { describe, expect, it } from "vitest";
import { busyWarning, parseBusy, updateErrorHint } from "./api";

describe("安装前的忙碌判定", () => {
  it("解析后端的 BUSY:分类:名称", () => {
    expect(parseBusy("BUSY:checkin:AgentRouter 签到")).toEqual({
      kind: "checkin",
      task: "AgentRouter 签到",
    });
    expect(parseBusy(new Error("BUSY:bind:AgentRouter 账号绑定"))).toEqual({
      kind: "bind",
      task: "AgentRouter 账号绑定",
    });
  });

  it("任务名里带冒号也完整保留", () => {
    expect(parseBusy("BUSY:zepp:刷步: 早上")?.task).toBe("刷步: 早上");
  });

  it("认不出的分类按「其它」算，名称照常带出来", () => {
    expect(parseBusy("BUSY:whatever:某件事")).toEqual({ kind: "other", task: "某件事" });
  });

  it("不是忙碌标记就不算", () => {
    // 普通的安装失败：得原样报给用户，不能当成「有任务在跑」
    expect(parseBusy("安装器启动失败")).toBeNull();
    expect(parseBusy("")).toBeNull();
    expect(parseBusy(undefined)).toBeNull();
    expect(parseBusy("BUSY:没有分类")).toBeNull();
  });

  it("后果说明按分类说，对得上正在跑的是什么", () => {
    const checkin = busyWarning({ kind: "checkin", task: "签到" });
    expect(checkin.title).toBe("正在执行「签到」");
    expect(checkin.consequence).toContain("待核实");
    expect(checkin.consequence).not.toContain("云端步数");

    const zepp = busyWarning({ kind: "zepp", task: "刷步" });
    expect(zepp.consequence).toContain("云端步数");

    const bind = busyWarning({ kind: "bind", task: "AgentRouter 账号绑定" });
    expect(bind.title).toBe("正在进行「AgentRouter 账号绑定」");
    expect(bind.consequence).toContain("这次绑定不会保存");

    expect(busyWarning({ kind: "other", task: "定时任务" }).consequence).toContain("中断这次执行");
  });
});

describe("版本被撤回时的提示", () => {
  it("不是「清单格式有误」：清单没问题，是那个版本不再提供了", () => {
    expect(updateErrorHint("up-to-date")).toContain("不再提供");
    expect(updateErrorHint("up-to-date")).not.toContain("清单");
  });
});
