import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateState } from "../api";
import type { UpdateController } from "../useUpdate";
import StatusPill from "./StatusPill";

const idle: UpdateState = {
  phase: "idle", info: null, downloaded: 0, total: 0, cached: false,
  error: null, errorKind: null,
};

function controller(over: Partial<UpdateController> = {}): UpdateController {
  return {
    state: idle,
    autoPreload: true,
    setAutoPreload: vi.fn(),
    ignore: vi.fn(),
    prompted: null,
    markPrompted: vi.fn(),
    busy: false,
    busyLabel: "",
    busyTask: null,
    speed: 0,
    sourceIndex: 1,
    policy: null,
    lastCheckedAt: null,
    isDismissed: () => false,
    openSignal: 0,
    openPanel: vi.fn(),
    check: vi.fn(),
    download: vi.fn(),
    install: vi.fn(),
    cancel: vi.fn(),
    dismiss: vi.fn(),
    refreshPolicy: vi.fn(),
    quitApp: vi.fn(),
    ...over,
  };
}

let host: HTMLDivElement;
let root: Root;

async function render(update: UpdateController) {
  await act(async () => { root.render(<StatusPill update={update} />); });
}

function pill(): HTMLElement | null {
  return host.querySelector(".status-pill");
}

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

describe("关于页的更新状态胶囊", () => {
  // 没查过就说「已是最新」是在编结论：用户可能装了个半年前的包
  it("从没检查过时说「尚未检查」，不冒充已是最新", async () => {
    await render(controller());
    expect(pill()?.textContent).toBe("尚未检查");
  });

  it("查过且没有新版本时说「已是最新」", async () => {
    await render(controller({ lastCheckedAt: Date.now() }));
    expect(pill()?.textContent).toBe("已是最新");
  });

  it("有新版本时带版本号，点胶囊请求打开弹框", async () => {
    const openPanel = vi.fn();
    await render(controller({
      openPanel,
      state: {
        ...idle,
        phase: "available",
        info: { version: "0.3.0", currentVersion: "0.2.2", body: null, date: null },
      },
    }));
    expect(pill()?.textContent).toBe("有新版本 v0.3.0");
    await act(async () => { (pill() as HTMLButtonElement).click(); });
    expect(openPanel).toHaveBeenCalled();
  });

  it("下载中显示百分比", async () => {
    await render(controller({
      state: { ...idle, phase: "downloading", downloaded: 47, total: 100 },
    }));
    expect(pill()?.textContent).toBe("下载中 47%");
  });

  it("失败时胶囊仍然可见，原始原因在 title 里", async () => {
    // 早期版本失败后什么都不显示，用户只剩一个孤零零的「重试」
    await render(controller({
      state: { ...idle, phase: "error", error: "连接超时", errorKind: "timeout" },
    }));
    expect(pill()?.textContent).toBe("更新失败");
    expect(pill()?.getAttribute("title")).toContain("连接超时");
  });

  it("版本被撤回不算失败：说「已是最新」", async () => {
    await render(controller({
      state: { ...idle, phase: "error", error: "已不再提供", errorKind: "up-to-date" },
    }));
    expect(pill()?.textContent).toBe("已是最新");
  });

  it("强制更新优先于其它状态", async () => {
    await render(controller({
      policy: { message: "请更新", min: "0.4.0" },
      state: {
        ...idle,
        phase: "available",
        info: { version: "0.4.1", currentVersion: "0.2.2", body: null, date: null },
      },
    }));
    expect(pill()?.textContent).toBe("需要更新");
  });

  it("「检查更新」按钮直接触发检查", async () => {
    const check = vi.fn();
    await render(controller({ check }));
    const button = [...host.querySelectorAll("button")].find((b) => b.textContent === "检查更新");
    await act(async () => { button!.click(); });
    expect(check).toHaveBeenCalled();
  });

  it("检查中时禁止再次点击", async () => {
    const check = vi.fn();
    await render(controller({ check, busy: true }));
    const button = [...host.querySelectorAll("button")].find((b) => b.textContent === "检查更新");
    expect(button?.disabled).toBe(true);
  });
});
