import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import ChangelogView from "./ChangelogView";
import type { ChangelogEntry } from "./changelog.generated";

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  // 项目里没有 @testing-library，act 的环境标记要自己打（同 TaskCard.test.tsx）
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const entry = (version: string): ChangelogEntry => ({
  version,
  date: "2026-12-20",
  summary: `${version} 的摘要`,
  items: [{ category: "修复", title: "改好了", text: "以前不行，现在行了。" }],
});

describe("更新历史", () => {
  it("按版本列出摘要与分类，第一个标「最新」", () => {
    act(() => root.render(<ChangelogView entries={[entry("0.3.0"), entry("0.2.0")]} />));

    expect(host.querySelectorAll(".cl-entry").length).toBe(2);
    expect(host.querySelector(".cl-latest")?.textContent).toBe("最新");
    expect(host.querySelector(".cl-summary")?.textContent).toContain("0.3.0 的摘要");
    expect(host.querySelector(".cl-group-title")?.textContent).toBe("修复");
  });

  it("条目标题加粗、正文跟在同一行", () => {
    act(() => root.render(<ChangelogView entries={[entry("0.3.0")]} />));

    expect(host.querySelector(".cl-group li strong")?.textContent).toBe("改好了");
    expect(host.querySelector(".cl-group li")?.textContent).toBe("改好了：以前不行，现在行了。");
  });

  it("默认折叠到 3 个版本，点「查看更早」展开剩余", () => {
    const entries = [entry("0.4.0"), entry("0.3.0"), entry("0.2.0"), entry("0.1.0")];
    act(() => root.render(<ChangelogView entries={entries} />));

    expect(host.querySelectorAll(".cl-entry").length).toBe(3);
    const more = host.querySelector<HTMLButtonElement>(".cl-more");
    expect(more?.textContent).toContain("查看更早的 1 个版本");

    act(() => more?.click());
    expect(host.querySelectorAll(".cl-entry").length).toBe(4);
    expect(host.querySelector(".cl-more")).toBeNull();
  });

  it("版本不够折叠时不出现「查看更多」", () => {
    act(() => root.render(<ChangelogView entries={[entry("0.2.0")]} />));
    expect(host.querySelector(".cl-more")).toBeNull();
  });

  it("没有历史时说一句，而不是渲染空壳", () => {
    act(() => root.render(<ChangelogView entries={[]} />));
    expect(host.querySelector(".changelog")).toBeNull();
    expect(host.textContent).toContain("还没有更新记录");
  });
});
