import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TimeEditor } from "./TimePicker";

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => { root.unmount(); });
  host.remove();
});

async function render(ui: ReactElement) {
  await act(async () => { root.render(ui); });
}

function part(label: string): HTMLInputElement {
  const el = host.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
  expect(el, `找不到输入框：${label}`).not.toBeNull();
  return el!;
}

function button(text: string): HTMLButtonElement {
  const el = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
  expect(el, `找不到按钮：${text}`).toBeDefined();
  return el!;
}

async function click(el: HTMLElement) {
  await act(async () => { el.click(); });
}

/** 走原生 setter + input 事件，React 19 的受控输入才认 */
async function type(el: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function openPanel() {
  await click(button("逐个添加"));
}

describe("逐个添加执行时点", () => {
  it("点击时点只替换这一项，重复或取消不改原计划", async () => {
    const onChange = vi.fn();
    await render(<TimeEditor compact required value="08:30 12:39 22:49" onInput={vi.fn()} onChange={onChange} />);
    await click(button("22:49"));
    expect(part("小时").value).toBe("22");
    await type(part("小时"), "12");
    await type(part("分钟"), "39");
    expect(button("已在列表").disabled).toBe(true);
    await click(button("取消修改"));
    expect(onChange).not.toHaveBeenCalled();
    await click(button("22:49"));
    await type(part("小时"), "06");
    await click(button("更新时间"));
    expect(onChange).toHaveBeenCalledWith(["06:49", "08:30", "12:39"]);
  });

  it("展开后不再有原生下拉，改成数字输入和常用分钟按钮", async () => {
    await render(<TimeEditor value="" onInput={vi.fn()} onChange={vi.fn()} required />);
    await openPanel();
    expect(host.querySelectorAll("select")).toHaveLength(0);
    expect(part("小时").value).toBe("08");
    expect(part("分钟").value).toBe("30");
    const quick = [...host.querySelectorAll(".time-quick-btn")].map((b) => b.textContent?.trim());
    expect(quick).toEqual(["00", "05", "10", "15", "20", "25", "30", "35", "40", "45", "50", "55"]);
  });

  it("整档时间点两下点完：选分钟再添加", async () => {
    const onChange = vi.fn();
    await render(<TimeEditor value="" onInput={vi.fn()} onChange={onChange} required />);
    await openPanel();
    await click(button("30"));
    expect(button("30").getAttribute("aria-pressed")).toBe("true");
    await click(button("添加时间"));
    expect(onChange).toHaveBeenLastCalledWith(["08:30"]);
  });

  it("非整档分钟直接键盘输入，不受 5 分钟档限制", async () => {
    const onChange = vi.fn();
    await render(<TimeEditor value="" onInput={vi.fn()} onChange={onChange} required />);
    await openPanel();
    await type(part("小时"), "12");
    await type(part("分钟"), "39");
    await click(button("添加时间"));
    expect(onChange).toHaveBeenLastCalledWith(["12:39"]);
  });

  it("一次输入多个时点会按时间排序", async () => {
    const onChange = vi.fn();
    await render(<TimeEditor value="09:05" onInput={vi.fn()} onChange={onChange} required />);
    await openPanel();
    await type(part("小时"), "8");
    await type(part("分钟"), "5");
    await click(button("添加时间"));
    expect(onChange).toHaveBeenLastCalledWith(["08:05", "09:05"]);
  });

  it("小时输满两位后自动跳到分钟", async () => {
    await render(<TimeEditor value="" onInput={vi.fn()} onChange={vi.fn()} required />);
    await openPanel();
    part("小时").focus();
    await type(part("小时"), "21");
    expect(document.activeElement).toBe(part("分钟"));
    expect(part("小时").value).toBe("21");
  });

  it("越界值报错并禁用添加；失焦后一位数补成两位", async () => {
    await render(<TimeEditor value="" onInput={vi.fn()} onChange={vi.fn()} required />);
    await openPanel();
    const hour = part("小时");
    await type(hour, "25");
    expect(hour.getAttribute("aria-invalid")).toBe("true");
    expect(host.textContent).toContain("小时请填 00–23。");
    expect(button("添加时间").disabled).toBe(true);

    await type(hour, "8");
    expect(hour.getAttribute("aria-invalid")).toBe("false");
    await act(async () => { hour.focus(); hour.blur(); });
    expect(hour.value).toBe("08");
  });

  it("已在列表的时间点直接提示并禁用添加", async () => {
    await render(<TimeEditor value="08:30" onInput={vi.fn()} onChange={vi.fn()} required />);
    await openPanel();
    expect(button("已在列表").disabled).toBe(true);
  });

  it("有撤销入口时先写草稿，点应用时间才回调", async () => {
    const onInput = vi.fn();
    const onChange = vi.fn();
    await render(<TimeEditor value="" onInput={onInput} onChange={onChange} onCancel={vi.fn()} required />);
    await openPanel();
    await click(button("30"));
    await click(button("添加时间"));
    expect(onInput).toHaveBeenLastCalledWith("08:30");
    expect(onChange).not.toHaveBeenCalled();
  });
});
