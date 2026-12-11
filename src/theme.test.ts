import { afterEach, describe, expect, it } from "vitest";
import { readMode, resolveTheme, STORAGE_KEY } from "./theme";

/** 模拟系统的 prefers-color-scheme。jsdom 默认没有 matchMedia。 */
function mockSystemDark(dark: boolean) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: dark && query.includes("dark"),
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}

function clearMatchMedia() {
  // @ts-expect-error 故意删掉，模拟不支持 matchMedia 的老环境
  delete window.matchMedia;
}

afterEach(() => {
  localStorage.clear();
  clearMatchMedia();
});

describe("resolveTheme", () => {
  it("测试前置：matchMedia 确实能被删除（否则「老环境」用例是假绿）", () => {
    mockSystemDark(true);
    expect(typeof window.matchMedia).toBe("function");
    clearMatchMedia();
    expect(typeof window.matchMedia).toBe("undefined");
  });

  it("固定档不受系统设置影响", () => {
    mockSystemDark(true);
    expect(resolveTheme("light")).toBe("light");
    mockSystemDark(false);
    expect(resolveTheme("dark")).toBe("dark");
  });

  it("自动档跟随系统深色", () => {
    mockSystemDark(true);
    expect(resolveTheme("system")).toBe("dark");
  });

  it("自动档跟随系统浅色", () => {
    mockSystemDark(false);
    expect(resolveTheme("system")).toBe("light");
  });

  it("没有 matchMedia 时保持深色（原界面就是深色）", () => {
    clearMatchMedia();
    expect(resolveTheme("system")).toBe("dark");
  });
});

describe("readMode", () => {
  it("没存过时默认自动", () => {
    expect(readMode()).toBe("system");
  });

  it("只认 light/dark，其它值一律回到自动", () => {
    localStorage.setItem(STORAGE_KEY, "light");
    expect(readMode()).toBe("light");
    localStorage.setItem(STORAGE_KEY, "dark");
    expect(readMode()).toBe("dark");
    localStorage.setItem(STORAGE_KEY, "purple");
    expect(readMode()).toBe("system");
  });
});
