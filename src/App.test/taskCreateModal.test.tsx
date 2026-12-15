import { act } from "react";
import { describe, expect, it } from "vitest";
import {
  answer,
  button,
  click,
  host,
  input,
  mocks,
  mount,
  settle,
  setupAppTest,
  type,
} from "./harness";

setupAppTest();

function dialog() {
  return host.querySelector<HTMLElement>('[role="dialog"]');
}

async function escapeKey() {
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  await settle();
}

describe("新建任务弹窗", () => {
  it("点「新建任务」打开模态弹窗，焦点落在弹窗上", async () => {
    await mount();
    expect(dialog()).toBeNull();

    await click("新建任务");

    const card = dialog();
    expect(card).not.toBeNull();
    expect(card!.getAttribute("aria-modal")).toBe("true");
    expect(card!.getAttribute("aria-labelledby")).toBe("task-create-title");
    expect(host.querySelector("#task-create-title")?.textContent).toBe("新建任务");
    expect(document.activeElement).toBe(card);
  });

  it("Esc 关闭，点遮罩关闭，点弹窗内容不关闭", async () => {
    await mount();
    await click("新建任务");

    await escapeKey();
    expect(dialog()).toBeNull();

    await click("新建任务");
    await act(async () => {
      host.querySelector<HTMLElement>(".modal-card")!.click();
    });
    await settle();
    expect(dialog(), "点卡片内部不该关").not.toBeNull();

    await act(async () => {
      host.querySelector<HTMLElement>(".modal-overlay")!.click();
    });
    await settle();
    expect(dialog()).toBeNull();
  });

  it("提交成功后弹窗关闭，列表里出现新任务", async () => {
    await mount();
    await click("新建任务");
    await click("人工签到提醒");
    await click("创建提醒");

    expect(host.querySelector(".modal-overlay")).toBeNull();
    expect(host.textContent).toContain("签到提醒");
  });

  it("提交进行中按 Esc 和点遮罩都关不掉，完成后自动消失", async () => {
    let resolveBind!: () => void;
    const pending = new Promise<void>((resolve) => {
      resolveBind = resolve;
    });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "bind_daily") await pending;
      return answer(name, args);
    });

    await mount();
    await click("新建任务");
    await click("后台自动签到");
    await type(input('input[name="alias"]'), "主号");
    await type(input('input[name="access"]'), "token-1");
    await click("验证并创建任务");

    expect(dialog()).not.toBeNull();
    expect(button("正在验证…")?.disabled).toBe(true);

    await escapeKey();
    expect(dialog(), "提交中 Esc 不关闭").not.toBeNull();

    await act(async () => {
      host.querySelector<HTMLElement>(".modal-overlay")!.click();
    });
    await settle();
    expect(dialog(), "提交中点遮罩不关闭").not.toBeNull();

    await act(async () => {
      resolveBind();
    });
    await settle();
    expect(dialog()).toBeNull();
  });
});
