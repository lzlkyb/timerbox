import { act, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import NumberField from "./NumberField";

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

function Host({ initial = 100, max = 100000, onBlur }: { initial?: number; max?: number; onBlur?: () => void }) {
  const [value, setValue] = useState(initial);
  return <NumberField label="步数" unit="步" min={0} max={max} value={value} onChange={setValue} onBlur={onBlur} />;
}

async function render(ui: ReactElement) {
  await act(async () => { root.render(ui); });
}

const field = () => host.querySelector<HTMLInputElement>('input[aria-label="步数"]')!;

async function type(el: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function blur(el: HTMLInputElement) {
  await act(async () => { el.focus(); el.blur(); });
}

describe("数字输入", () => {
  it("带单位和数字键盘，失焦后把前导零规范化", async () => {
    const onBlur = vi.fn();
    await render(<Host onBlur={onBlur} />);
    expect(field().getAttribute("inputmode")).toBe("numeric");
    expect(host.querySelector(".number-unit")?.textContent).toBe("步");
    await type(field(), "008");
    expect(field().value).toBe("008");
    await blur(field());
    expect(field().value).toBe("8");
    expect(onBlur).toHaveBeenCalled();
    expect(field().getAttribute("aria-invalid")).toBe("false");
  });

  it("越界时保留输入并就地红框提示，失焦也不提交", async () => {
    const onBlur = vi.fn();
    await render(<Host max={30} onBlur={onBlur} />);
    await type(field(), "50");
    expect(field().getAttribute("aria-invalid")).toBe("true");
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("范围 0–30 步");
    await blur(field());
    expect(onBlur).not.toHaveBeenCalled();
    expect(field().value).toBe("50");
  });

  it("清空后失焦回到当前有效值", async () => {
    await render(<Host />);
    await type(field(), "");
    expect(field().value).toBe("");
    await blur(field());
    expect(field().value).toBe("100");
  });
});
