import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import UpgradeWelcomeBar from "./UpgradeWelcomeBar";

const RUN_KEY = "timerbox_last_run_version";
const SEEN_KEY = "timerbox.changelog.seen";

let host: HTMLDivElement;
let root: Root;

async function render(currentVersion: string, onOpenHistory = vi.fn()) {
  await act(async () => {
    root.render(<UpgradeWelcomeBar currentVersion={currentVersion} onOpenHistory={onOpenHistory} />);
  });
  return onOpenHistory;
}

function bar(): HTMLElement | null {
  return host.querySelector(".upgrade-welcome");
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  localStorage.clear();
  vi.useFakeTimers();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => { root.unmount(); });
  host.remove();
  vi.useRealTimers();
});

describe("升级后的欢迎条", () => {
  it("回退版本不报升级成功", async () => {
    localStorage.setItem(RUN_KEY, "0.3.1");
    await render("0.3.0");
    expect(bar()).toBeNull();
  });

  it("安装后重新运行仍未达到目标，提示未完成并消费记录", async () => {
    localStorage.setItem(RUN_KEY, "0.2.4");
    localStorage.setItem("timerbox_pending_update_version", "0.3.0");
    await render("0.2.4");
    expect(bar()?.textContent).toContain("上次更新未完成");
    expect(localStorage.getItem("timerbox_pending_update_version")).toBeNull();
  });
  it("首次安装不显示，免得新用户以为自己刚升级过", async () => {
    await render("0.2.2");
    expect(bar()).toBeNull();
    // 仍然要记下这次运行的版本，否则下次启动就会被当成「升级」
    expect(localStorage.getItem(RUN_KEY)).toBe("0.2.2");
  });

  it("版本变了就浮出来，并写清从哪一版来的", async () => {
    localStorage.setItem(RUN_KEY, "0.2.1");
    await render("0.2.2");
    expect(bar()?.textContent).toContain("已升级到");
    expect(bar()?.textContent).toContain("v0.2.2");
    expect(bar()?.textContent).toContain("从 v0.2.1");
  });

  it("同一版本再次启动不再出现", async () => {
    localStorage.setItem(RUN_KEY, "0.2.2");
    await render("0.2.2");
    expect(bar()).toBeNull();
  });

  // 这是 cc-bridge 踩过的坑：复用「上次看过更新历史的版本」会顺手清掉未读红点
  it("不碰更新历史的已读记录", async () => {
    localStorage.setItem(SEEN_KEY, "0.2.0");
    localStorage.setItem(RUN_KEY, "0.2.1");
    await render("0.2.2");
    expect(localStorage.getItem(SEEN_KEY)).toBe("0.2.0");
  });

  it("点「查看更新内容」把用户带到历史", async () => {
    localStorage.setItem(RUN_KEY, "0.2.1");
    const onOpenHistory = await render("0.2.2");
    const link = [...host.querySelectorAll("button")].find((b) => b.textContent === "查看更新内容");
    await act(async () => { link!.click(); });
    expect(onOpenHistory).toHaveBeenCalled();
  });

  it("9 秒后自动隐去", async () => {
    localStorage.setItem(RUN_KEY, "0.2.1");
    await render("0.2.2");
    expect(bar()).not.toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(9000); });
    expect(bar()).toBeNull();
  });

  it("可以手动关掉", async () => {
    localStorage.setItem(RUN_KEY, "0.2.1");
    await render("0.2.2");
    const close = host.querySelector(".uw-close") as HTMLButtonElement;
    await act(async () => { close.click(); });
    expect(bar()).toBeNull();
  });
});
