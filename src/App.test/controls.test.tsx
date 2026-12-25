import { act } from "react";
import { describe, expect, it } from "vitest";
import {
  answer,
  argsOf,
  backend,
  click,
  config,
  host,
  input,
  mocks,
  mount,
  toast,
  type,
  setupAppTest,
  settle,
  selectSoftware,
} from "./harness";

setupAppTest();

describe("交互控件升级", () => {
  it("新建任务：未选账号时说明禁用原因，首屏可选星期，更多设置可选随机延迟", async () => {
    localStorage.setItem("timerbox.zeppStepsAck", "1");
    backend.config = config({
      accounts: [
        { id: "acc-1", user: "13800001111", password: "pw", enabled: true },
        { id: "acc-2", user: "13900002222", password: "pw", enabled: true },
      ],
      tasks: [],
    });
    await mount();
    await click("新建任务");
    await selectSoftware("zepp-step");
    const dialog = host.querySelector<HTMLElement>('[role="dialog"]')!;
    const submit = dialog.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(dialog.querySelector(".create-block-reason")?.textContent).toBe("请至少选择一个执行账号");
    expect(submit.disabled).toBe(true);
    expect(submit.title).toBe("请至少选择一个执行账号");

    const picks = [...dialog.querySelectorAll<HTMLInputElement>(".account-pick input")];
    await act(async () => { picks[0].click(); });
    expect(dialog.querySelector(".create-block-reason")).toBeNull();
    expect(submit.disabled).toBe(false);

    expect(dialog.querySelector(".random-delay")).toBeNull();
    expect([...dialog.querySelectorAll(".week-pill")].map((b) => b.textContent?.trim()))
      .toEqual(["一", "二", "三", "四", "五", "六", "日"]);
    const workdays = [...dialog.querySelectorAll<HTMLButtonElement>(".week-preset")]
      .find((b) => b.textContent?.trim() === "工作日")!;
    await act(async () => { workdays.click(); });
    expect(dialog.querySelector(".create-preview")?.textContent).toContain("工作日");

    await click("更多设置");
    const delay = [...dialog.querySelectorAll<HTMLButtonElement>(".random-delay .preset-btn")]
      .find((b) => b.textContent?.trim() === "15 分钟")!;
    await act(async () => { delay.click(); });
    expect(dialog.querySelector(".create-preview")?.textContent).toContain("延迟 0–15 分钟");

    await click("返回任务");
    await click("创建任务");
    expect(argsOf("add_zepp_tasks")).toMatchObject({
      plan: { schedule: { weekdays: [1, 2, 3, 4, 5], jitter_mins: 15 } },
    });
  });

  it("账号密码默认遮罩显示，修改时可显隐，保存成功后给出已保存状态", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001234", password: "", enabled: true }],
      tasks: [],
    });
    await mount();
    await click("账号");
    expect(host.querySelector(".inline-pwd")).toBeNull();
    expect(host.querySelector(".password-mask")?.textContent).toContain("已保存");

    await click("修改密码");
    expect(input(".inline-pwd").type).toBe("password");
    await act(async () => { host.querySelector<HTMLButtonElement>(".password-toggle")!.click(); });
    expect(input(".inline-pwd").type).toBe("text");
    await type(input(".inline-pwd"), "new-secret");
    await click("保存密码");
    await settle();

    expect(argsOf("set_password")).toEqual({ user: "13800001234", password: "new-secret" });
    expect(host.querySelector(".password-saved")?.getAttribute("role")).toBe("status");
    expect(host.querySelector(".password-saved")?.textContent).toContain("已保存");
    expect(host.querySelector(".inline-pwd")).toBeNull();
  });

  it("密码保存失败时保留编辑内容并提示原因", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "13800001234", password: "", enabled: true }],
      tasks: [],
    });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "set_password") throw "磁盘只读";
      return answer(name, args);
    });
    await mount();
    await click("账号");
    await click("修改密码");
    await type(input(".inline-pwd"), "pw-new");
    await click("保存密码");
    await settle();

    expect(toast()).toContain("密码保存失败");
    expect(input(".inline-pwd").value).toBe("pw-new");
  });

  it("设置页账号间隔带单位，越界时就地提示且不落盘", async () => {
    await mount();
    await click("设置");
    await click("任务执行");
    const field = input("#account-gap");
    expect(field.getAttribute("inputmode")).toBe("numeric");
    expect(host.querySelector("#account-gap-unit")?.textContent).toBe("秒");
    await type(field, "4000");
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(host.querySelector("#view-settings .field-error")?.textContent).toContain("范围 0–3600 秒");
    await act(async () => { field.focus(); field.blur(); });
    expect(host.textContent).toContain("范围 0–3600 秒");
    expect(backend.config.sleep_gap_secs).toBe(15);
  });

  it("设置页修改账号间隔后显示已保存反馈", async () => {
    await mount();
    await click("设置");
    await click("任务执行");
    const field = input("#account-gap");
    await type(field, "30");
    await act(async () => { field.focus(); field.blur(); });
    await settle();

    expect(argsOf("save_config").cfg).toMatchObject({ sleep_gap_secs: 30 });
    expect(host.querySelector("#view-settings [role=status]")?.textContent).toContain("账号间隔已保存");
  });
});
