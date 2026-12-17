import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import PasswordField from "./PasswordField";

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

const toggle = (label: string) => host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);

describe("统一密码输入框", () => {
  it("默认隐藏，点显隐按钮在密码与明文间切换", async () => {
    const onToggle = vi.fn();
    await render(<PasswordField visible={false} onToggle={onToggle} aria-label="密码" value="secret" onChange={() => {}} />);
    const input = host.querySelector<HTMLInputElement>('input[aria-label="密码"]')!;
    expect(input.type).toBe("password");
    expect(toggle("显示密码")?.getAttribute("aria-pressed")).toBe("false");
    await act(async () => { toggle("显示密码")!.click(); });
    expect(onToggle).toHaveBeenCalled();

    await render(<PasswordField visible onToggle={onToggle} aria-label="密码" value="secret" onChange={() => {}} />);
    expect(input.type).toBe("text");
    expect(toggle("隐藏密码")?.getAttribute("aria-pressed")).toBe("true");
  });

  it("普通登录密码不需要显隐按钮时不渲染切换按钮", async () => {
    await render(<PasswordField visible={false} showToggle={false} onToggle={() => {}} aria-label="密码" value="" onChange={() => {}} />);
    expect(host.querySelector("button")).toBeNull();
    expect(host.querySelector("input")?.type).toBe("password");
  });
});
