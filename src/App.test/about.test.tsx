import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import { click, host, mount, setupAppTest } from "./harness";

// 真实 CHANGELOG 目前只有 0.2.2 一版，未读红点与折叠都要多版本才测得出来。
// mock 的是生成物本身；关于卡片的版本号读 package.json，不受影响。
vi.mock("../changelog.generated", () => ({
  CHANGELOG: [
    {
      version: "0.3.0",
      date: "2026-12-20",
      summary: "三版摘要",
      items: [{ category: "新增", title: "三号功能", text: "三是三。" }],
    },
    {
      version: "0.2.2",
      date: "2026-12-11",
      summary: "二版摘要",
      items: [{ category: "修复", title: "二号修复", text: "二是二。" }],
    },
  ],
}));

setupAppTest();

describe("关于与更新历史", () => {
  it("设置页底部有关于卡片，点开能看到历史条目", async () => {
    await mount();
    await click("设置");

    expect(host.textContent).toContain("TimerBox v");

    await click("关于与更新");
    await click("更新历史");
    const history = host.querySelector<HTMLElement>('#changelog-history[role="region"]')!;
    expect(history.tabIndex).toBe(0);
    expect(host.textContent).toContain("三号功能");
    expect(host.textContent).not.toContain("二号修复");
    await click("查看更早的 1 个版本");
    expect(host.textContent).toContain("二号修复");
    expect(document.activeElement).toBe(history);
    await act(async () => {
      history.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(host.querySelector("#changelog-history")).toBeNull();
    expect(document.activeElement).toBe(host.querySelector(".about-toggle"));
  });

  it("首次安装不挂红点：新用户一进来看到「有更新」会以为是故障", async () => {
    await mount();
    expect(host.querySelector(".nav-dot")).toBeNull();
  });

  it("有没看过的版本时设置上挂点，点进去即标记已读并展开历史", async () => {
    localStorage.setItem("timerbox.changelog.seen", "0.2.2");
    await mount();

    expect(host.querySelector(".nav-dot")).not.toBeNull();

    await click("设置");

    expect(host.querySelector(".nav-dot")).toBeNull();
    expect(localStorage.getItem("timerbox.changelog.seen")).toBe("0.3.0");
    // 有未读时进设置会直接把历史摆到眼前，不用再点一次
    expect(host.querySelector("#changelog-history")).not.toBeNull();
  });
});
