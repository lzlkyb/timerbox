import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateState } from "../api";
import UpdateProgress from "./UpdateProgress";

const base: UpdateState = {
  phase: "downloading",
  info: null,
  downloaded: 0,
  total: 0,
  cached: false,
  error: null,
  errorKind: null,
};

let host: HTMLDivElement;
let root: Root;

async function render(state: UpdateState, speed = 0, sourceIndex = 1) {
  const percent = state.total > 0 ? Math.round((state.downloaded / state.total) * 100) : null;
  await act(async () => {
    root.render(<UpdateProgress state={state} percent={percent} speed={speed} sourceIndex={sourceIndex} />);
  });
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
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

describe("下载进度读数", () => {
  it("非下载态什么都不渲染", async () => {
    await render({ ...base, phase: "idle" });
    expect(host.querySelector(".update-progress")).toBeNull();
  });

  it("显示百分比、已下载、速度与剩余时间", async () => {
    await render({ ...base, downloaded: 2 * 1024 * 1024, total: 10 * 1024 * 1024 }, 1024 * 1024);
    expect(host.textContent).toContain("20%");
    expect(host.textContent).toContain("1.00 MB/s");
    expect(host.textContent).toContain("剩余 8 秒");
  });

  it("切过源时说明切到了第几个", async () => {
    await render({ ...base, downloaded: 10, total: 100 }, 0, 3);
    expect(host.textContent).toContain("已切换到第 3 个源");
  });

  // 多源竞速里某条连接死了，速度读数会冻住不动 —— 不换一句话就是在骗人
  it("1.5 秒没有新进度就说「等待响应」，并撤掉旧速度", async () => {
    await render({ ...base, downloaded: 2 * 1024 * 1024, total: 10 * 1024 * 1024 }, 1024 * 1024);
    expect(host.textContent).toContain("1.00 MB/s");

    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });

    expect(host.textContent).toContain("等待响应");
    expect(host.textContent).not.toContain("1.00 MB/s");
  });

  it("有新进度就恢复正常读数", async () => {
    await render({ ...base, downloaded: 2 * 1024 * 1024, total: 10 * 1024 * 1024 }, 1024 * 1024);
    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    expect(host.textContent).toContain("等待响应");

    // 心跳回来：继续下载，不该还挂着「等待响应」
    await render({ ...base, downloaded: 3 * 1024 * 1024, total: 10 * 1024 * 1024 }, 1024 * 1024);
    expect(host.textContent).not.toContain("等待响应");
    expect(host.textContent).toContain("30%");
  });

  // 字节收齐到 staged 之间要做验签 + 落盘；这段时间没有进度事件是正常的，
  // 既不能说「等待响应」，也不能停在「100%」不说在干什么。
  it("字节收齐后说「正在校验安装包」，且不误判成卡死", async () => {
    await render({ ...base, downloaded: 10 * 1024 * 1024, total: 10 * 1024 * 1024 }, 1024 * 1024);
    expect(host.textContent).toContain("正在校验安装包");

    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(host.textContent).toContain("正在校验安装包");
    expect(host.textContent).not.toContain("等待响应");
  });
});
