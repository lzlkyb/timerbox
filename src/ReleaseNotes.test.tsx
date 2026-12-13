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
      items: [
        { category: "修复", title: "四号修复", text: "顺手修的。" },
        { category: "新增", title: "四号功能", text: "这是第四版。" },
      ],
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
  it("只升一个版本：正文用清单里的，不单开亮点、也没有折叠", () => {
    act(() => root.render(<ReleaseNotes info={info()} />));

    expect(host.querySelector(".update-notes-view")?.textContent).toContain("修好了下载失败");
    expect(host.querySelector(".rn-fold")).toBeNull();
    // 一版的条目就在正文里，再「精选」一遍是噪音；总数也不必说
    expect(host.querySelector(".rn-highlights")).toBeNull();
    expect(host.querySelector(".rn-stats")).toBeNull();
  });

  it("跨了好几个版本：统计说清总量，旧版本默认收起、点开才挂出来", () => {
    act(() => root.render(<ReleaseNotes info={info({ currentVersion: "0.2.2" })} />));

    // 0.4.0 两条 + 0.3.0 一条
    expect(host.textContent).toContain("2 个版本共 3 条更新");
    expect(host.querySelector(".rn-fold-toggle")?.textContent).toContain("跨过了 1 个版本");

    // 收起时不挂载：一次跨十个版本不该先把十个版本的 DOM 都建一遍
    const body = host.querySelector(".rn-fold-body") as HTMLElement;
    expect(body.hidden).toBe(true);
    expect(body.innerHTML).toBe("");

    act(() => (host.querySelector(".rn-fold-toggle") as HTMLButtonElement).click());
    expect(body.hidden).toBe(false);
    expect(body.textContent).toContain("三号修复");
  });

  it("分类计数按出现顺序来，和下面条目的顺序对得上", () => {
    act(() => root.render(<ReleaseNotes info={info({ currentVersion: "0.2.2" })} />));

    const chips = [...host.querySelectorAll(".rn-chip")].map((el) => el.textContent);
    // 0.4.0 里「修复」写在前面，所以徽章先出修复；两版各有一条修复
    expect(chips).toEqual(["修复2", "新增1"]);
  });

  it("亮点每个版本最多取一条，不会三条全来自最新那版", () => {
    act(() => root.render(<ReleaseNotes info={info({ currentVersion: "0.2.2" })} />));

    const picks = [...host.querySelectorAll(".rn-highlights li")];
    expect(picks.length).toBe(2);
    expect(picks[0].textContent).toContain("来自 v0.4.0");
    expect(picks[1].textContent).toContain("来自 v0.3.0");
    // 0.4.0 里有「修复」和「新增」，按重要度该选新增
    expect(picks[0].textContent).toContain("四号功能");
  });

  it("清单没带正文时，用包内历史兜底目标版，而不是显示空白", () => {
    act(() => root.render(<ReleaseNotes info={info({ currentVersion: "0.2.2", body: null })} />));

    expect(host.querySelector(".update-notes-view")).toBeNull();
    // 目标版 0.4.0 直接渲染；0.3.0 在折叠里，收起时不算在内
    expect(host.querySelectorAll(".cl-entry").length).toBe(1);
    expect(host.textContent).toContain("四号功能");
    expect(host.textContent).toContain("来自 v0.4.0");
  });

  it("没有正文、也没跨版本：什么都不渲染，不留一个空框", () => {
    act(() =>
      root.render(<ReleaseNotes info={info({ version: "0.2.2", currentVersion: "0.2.2", body: "" })} />),
    );

    expect(host.innerHTML).toBe("");
  });
});
