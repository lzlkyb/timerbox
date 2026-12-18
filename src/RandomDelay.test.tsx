import { act, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import RandomDelay from "./RandomDelay";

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

function Host({ initial = 0, onBlur }: { initial?: number; onBlur?: () => void }) {
  const [value, setValue] = useState(initial);
  return <RandomDelay value={value} onChange={setValue} onBlur={onBlur} />;
}

async function render(ui: ReactElement) {
  await act(async () => { root.render(ui); });
}

function button(text: string): HTMLButtonElement {
  const el = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
  expect(el, `找不到按钮：${text}`).toBeDefined();
  return el!;
}

const custom = () => host.querySelector<HTMLInputElement>('input[aria-label="随机延迟自定义分钟"]')!;

async function click(el: HTMLElement) {
  await act(async () => { el.click(); });
}

async function type(el: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("随机延迟", () => {
  it("常用档一点即选，选定档位高亮", async () => {
    await render(<Host />);
    const presets = [...host.querySelectorAll(".preset-btn")].map((b) => b.textContent?.trim());
    expect(presets).toEqual(["准点", "5 分钟", "10 分钟", "15 分钟", "30 分钟"]);
    expect(button("准点").getAttribute("aria-pressed")).toBe("true");

    await click(button("10 分钟"));
    expect(button("10 分钟").getAttribute("aria-pressed")).toBe("true");
    expect(button("准点").getAttribute("aria-pressed")).toBe("false");
    expect(custom().value).toBe("10");
  });

  it("自定义分钟可以直接输入非整档", async () => {
    await render(<Host />);
    await type(custom(), "7");
    expect(custom().value).toBe("7");
    expect(custom().getAttribute("aria-invalid")).toBe("false");
    expect(button("10 分钟").getAttribute("aria-pressed")).toBe("false");
  });

  it("越界时不提交并在字段内提示，失焦也不保存", async () => {
    const onBlur = vi.fn();
    await render(<Host onBlur={onBlur} />);
    await type(custom(), "150");
    expect(custom().getAttribute("aria-invalid")).toBe("true");
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("范围 0–120 分钟");
    await act(async () => { custom().focus(); custom().blur(); });
    expect(onBlur).not.toHaveBeenCalled();

    await type(custom(), "8");
    expect(host.querySelector('[role="alert"]')).toBeNull();
    await act(async () => { custom().focus(); custom().blur(); });
    expect(onBlur).toHaveBeenCalled();
    expect(custom().value).toBe("8");
  });

  it("清空后失焦回到当前有效值", async () => {
    await render(<Host initial={15} />);
    await type(custom(), "");
    await act(async () => { custom().focus(); custom().blur(); });
    expect(custom().value).toBe("15");
  });
});
