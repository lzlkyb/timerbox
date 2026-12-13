import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ReleaseNotes from "./ReleaseNotes";
import type { UpdateInfo } from "./api";

// 打包进客户端的版本表只有已发布的那几版，跨版本聚合必须靠多版本才测得出来。
// mock 的是生成物本身，被测代码仍然走真实的 versionsBetween / 渲染路径。
vi.mock("./changelog.generated", () => ({
  CHANGELOG: [
    {
      version: "0.4.0",
      date: "2026-12-20",
      summary: "四",
      items: [{ category: "新增", title: "四号功能", text: "这是第四版。" }],
    },
    {
      version: "0.3.0",
      date: "2026-12-15",
      summary: "三",
      items: [{ category: "修复", title: "三号修复", text: "这是第三版。" }],
    },
    {
      version: "0.2.2",
      date: "2026-12-11",
      summary: "二",
      items: [{ category: "优化", title: "二号优化", text: "这是第二版。" }],
    },
  ],
}));

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const info = (over: Partial<UpdateInfo> = {}): UpdateInfo => ({
  version: "0.4.0",
  currentVersion: "0.3.0",
  body: "### 更新摘要\n修好了下载失败。",
  date: "2026-12-20",
  ...over,
});

describe("更新弹框里的说明", () => {
  it("只升一个版本：正文用清单里的，不去动历史", () => {
    act(() => root.render(<ReleaseNotes info={info()} />));

    expect(host.querySelector(".update-notes-view")?.textContent).toContain("修好了下载失败");
    expect(host.querySelector(".release-notes-more")).toBeNull();
    expect(host.querySelector(".cl-entry")).toBeNull();
  });

  it("跨了好几个版本：把被跳过的版本一并列出", () => {
    act(() => root.render(<ReleaseNotes info={info({ currentVersion: "0.2.2" })} />));

    expect(host.querySelector(".release-notes-more")?.textContent).toContain("跳过了 1 个版本");
    expect(host.querySelectorAll(".cl-entry").length).toBe(1);
    expect(host.textContent).toContain("三号修复");
  });

  it("清单没带正文时，用包内历史兜底，而不是显示空白", () => {
    act(() => root.render(<ReleaseNotes info={info({ currentVersion: "0.2.2", body: null })} />));

    expect(host.querySelector(".update-notes-view")).toBeNull();
    // 0.4.0 与 0.3.0 两版
    expect(host.querySelectorAll(".cl-entry").length).toBe(2);
    expect(host.textContent).toContain("四号功能");
    expect(host.textContent).toContain("三号修复");
  });

  it("没有正文、也没跨版本：什么都不渲染，不留一个空框", () => {
    act(() =>
      root.render(<ReleaseNotes info={info({ version: "0.2.2", currentVersion: "0.2.2", body: "" })} />),
    );

    expect(host.innerHTML).toBe("");
  });
});
