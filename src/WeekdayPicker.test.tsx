import { act, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import WeekdayPicker, { weekdayText } from "./WeekdayPicker";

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

function Host({ initial, onChange }: { initial: number[]; onChange?: (days: number[]) => void }) {
  const [value, setValue] = useState(initial);
  return <WeekdayPicker value={value} onChange={(days) => { setValue(days); onChange?.(days); }} />;
}

async function render(ui: ReactElement) {
  await act(async () => { root.render(ui); });
}

function day(label: string): HTMLButtonElement {
  return host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
}

function button(text: string): HTMLButtonElement {
  const el = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
  expect(el, `找不到按钮：${text}`).toBeDefined();
  return el!;
}

describe("重复星期选择", () => {
  it("固定周一到周日顺序，并提供每天/工作日/周末快捷档", async () => {
    await render(<Host initial={[0, 1, 2, 3, 4, 5, 6]} />);
    expect([...host.querySelectorAll(".week-pill")].map((b) => b.textContent?.trim()))
      .toEqual(["一", "二", "三", "四", "五", "六", "日"]);
    expect(host.querySelectorAll(".week-presets .week-preset")).toHaveLength(3);
    expect(button("每天").getAttribute("aria-pressed")).toBe("true");
    expect(button("工作日").getAttribute("aria-pressed")).toBe("false");
  });

  it("快捷档与单日切换都会回调完整星期数组", async () => {
    const onChange = vi.fn();
    await render(<Host initial={[0, 1, 2, 3, 4, 5, 6]} onChange={onChange} />);
    await act(async () => { button("工作日").click(); });
    expect(onChange).toHaveBeenLastCalledWith([1, 2, 3, 4, 5]);
    expect(button("工作日").getAttribute("aria-pressed")).toBe("true");

    await act(async () => { day("周六").click(); });
    expect(onChange).toHaveBeenLastCalledWith([1, 2, 3, 4, 5, 6]);

    await act(async () => { button("周末").click(); });
    expect(onChange).toHaveBeenLastCalledWith([0, 6]);
  });

  it("取消最后一天时不回调，就地说明原因而不是弹提示", async () => {
    const onChange = vi.fn();
    await render(<Host initial={[1]} onChange={onChange} />);
    await act(async () => { day("周一").click(); });
    expect(onChange).not.toHaveBeenCalled();
    expect(day("周一").getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelector(".week-note")?.textContent).toContain("至少要保留一天");
    expect(host.querySelector(".week-note")?.getAttribute("role")).toBe("status");
  });

  it("文案按周一到周日顺序展示，并识别常用组合", () => {
    expect(weekdayText([0, 1, 2, 3, 4, 5, 6])).toBe("每天");
    expect(weekdayText([5, 4, 3, 2, 1])).toBe("工作日");
    expect(weekdayText([6, 0])).toBe("周末");
    expect(weekdayText([0, 3, 1])).toBe("周一、周三、周日");
  });
});
