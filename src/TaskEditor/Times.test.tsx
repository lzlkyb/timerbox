import { act } from "react";
import { expect, it } from "vitest";
import { argsOf, button, click, host, input, mount, press, selectSoftware, setupAppTest, type } from "../App.test/harness";

setupAppTest();

async function create() {
  await mount();
  await click("新建任务");
  await selectSoftware("zepp-step");
}

function chips() {
  return [...host.querySelectorAll(".ed-time")].map(chip =>
    [...chip.querySelectorAll("input")].map(field => field.value).join(":"),
  );
}

async function paste(field: HTMLInputElement, text: string) {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { getData: () => text } });
  await act(async () => { field.dispatchEvent(event); });
  expect(event.defaultPrevented).toBe(true);
}

async function escape(field: HTMLElement, isComposing = false) {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: "Escape", isComposing });
  await act(async () => { field.dispatchEvent(event); });
  expect(event.defaultPrevented).toBe(!isComposing);
}

it("在小时和分钟粘贴完整时间只替换当前时点，提交时保留其他值", async () => {
  await create();
  await paste(input('[aria-label="时点 1 小时"]'), " 9：15\n");
  await paste(input('[aria-label="时点 2 分钟"]'), "07:32");
  expect(chips()).toEqual(["09:15", "07:32", "22:49"]);
  await click("创建任务");
  expect(argsOf("add_zepp_tasks")).toMatchObject({ plan: { schedule: { times: ["07:32", "09:15", "22:49"] } } });
});

it("重复、非法和多时点粘贴均提示原因，原列表不变，修正后清掉提示", async () => {
  await create();
  const hour = input('[aria-label="时点 1 小时"]');
  for (const [value, reason] of [["12:39", "已存在"], ["25:80", "24 小时"], ["240", "24 小时"],
    ["09:15，10:00", "批量编辑"], ["09:15 9:15", "批量编辑"]]) {
    await paste(hour, value);
    expect(host.querySelector(".create-time [role=alert]")?.textContent).toContain(reason);
    expect(chips()).toEqual(["08:30", "12:39", "22:49"]);
  }
  await paste(hour, "7");
  expect(chips()).toEqual(["07:30", "12:39", "22:49"]);
  expect(host.querySelector(".create-time [role=alert]")).toBeNull();
});

it("手动输入重复时点给出合并提示，删除末项仍能接着用键盘编辑", async () => {
  await create();
  await type(input('[aria-label="时点 3 小时"]'), "08");
  await type(input('[aria-label="时点 3 分钟"]'), "30");
  expect(host.querySelector(".create-time [role=status]")?.textContent).toContain("1 个重复时点");
  const remove = host.querySelectorAll<HTMLButtonElement>(".time-chip-x")[2];
  remove.focus();
  await press(remove, "删除最后一项");
  expect(document.activeElement).toBe(input('[aria-label="时点 2 小时"]'));
  expect(host.querySelector(".create-time [role=status]")).toBeNull();
  await type(input('[aria-label="时点 2 小时"]'), "");
  expect(input('[aria-label="时点 2 小时"]').getAttribute("aria-invalid")).toBe("true");
  expect(button("创建任务")?.disabled).toBe(true);
  await paste(input('[aria-label="时点 2 小时"]'), "10:30");
  expect(button("创建任务")?.disabled).toBe(false);
});

it("批量 Esc 先收起编辑区，保留修改并合并重复项，输入法期间不收起", async () => {
  await create();
  await click("批量编辑");
  const field = input(".create-time textarea");
  await type(field, "21:00、8：30 08:30");
  expect(host.querySelector(".create-time")?.textContent).toContain("1 个重复时点");
  await escape(field, true);
  expect(document.activeElement).toBe(field);
  await escape(field);
  expect(chips()).toEqual(["08:30", "21:00"]);
  expect(document.activeElement).toBe(button("批量编辑"));
  expect(host.querySelector("dialog[open]")).toBeNull();
  await escape(button("批量编辑")!);
  expect(button("放弃创建")).toBeDefined();
});

it("编辑中手动改出重复时间后再添加，保存的排期与预览一致", async () => {
  await mount();
  await press(host.querySelector(".expand-task"), "编辑任务");
  await press(host.querySelector(".ed-add"), "添加时点");
  await type(input('[aria-label="时点 2 小时"]'), "08");
  await press(host.querySelector(".ed-add"), "再次添加时点");
  await click("保存修改");
  expect(argsOf("save_config").cfg).toMatchObject({ tasks: [{ schedule: { times: ["08:30", "11:30"] } }] });
});

it("编辑删除最后一个时点自动进入批量，Esc 后可找回非法草稿再修正保存", async () => {
  await mount();
  await press(host.querySelector(".expand-task"), "编辑任务");
  await press(host.querySelector(".time-chip-x"), "删除时点");
  expect(button("完成编辑")?.disabled).toBe(true);
  expect(host.querySelector(".create-time")?.textContent).toContain("至少");
  const field = input(".create-time textarea");
  await type(field, "08:30，19:");
  expect(field.getAttribute("aria-invalid")).toBe("true");
  await escape(field);
  expect(host.querySelector(".create-time textarea")).toBeNull();
  expect(host.querySelector(".create-time [role=alert]")?.textContent).toContain("批量编辑");
  expect(document.activeElement).toBe(button("批量编辑"));
  await click("批量编辑");
  expect(input(".create-time textarea").value).toBe("08:30，19:");
  await type(input(".create-time textarea"), "08:30 19:45");
  await click("完成编辑");
  await click("保存修改");
  expect(argsOf("save_config").cfg).toMatchObject({ tasks: [{ schedule: { times: ["08:30", "19:45"] } }] });
});
