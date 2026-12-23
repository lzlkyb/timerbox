import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, type UpdateState } from "./api";
import { useUpdate } from "./useUpdate";
import UpdatePanel from "./UpdatePanel";

const mocks = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
  unavailable: new Set<string>(),
  invoke: vi.fn(),
  openUrl: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: mocks.openUrl }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    if (mocks.unavailable.has(name)) throw new Error("暂时无法订阅");
    mocks.handlers.set(name, handler);
    return () => { mocks.handlers.delete(name); };
  }),
}));

const idle: UpdateState = {
  phase: "idle", info: null, downloaded: 0, total: 0, cached: false,
  error: null, errorKind: null,
};
const available: UpdateState = {
  ...idle, phase: "available",
  info: { packageId: "pkg-a", version: "0.3.0", currentVersion: "0.2.0", body: "修复更新", date: null },
};
let host: HTMLDivElement;
let root: Root;
let controller: ReturnType<typeof useUpdate>;
function Harness() {
  controller = useUpdate(vi.fn());
  return <UpdatePanel update={controller} />;
}
async function emit(state: UpdateState) {
  await act(async () => { mocks.handlers.get("update:state")!({ payload: state }); });
}
async function click(text: string) {
  const button = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === text || b.getAttribute("aria-label") === text);
  expect(button, `找不到按钮：${text}`).toBeDefined();
  await act(async () => { button!.click(); });
}
async function mount() {
  await act(async () => { root.render(<Harness />); });
}
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  localStorage.clear();
  vi.useFakeTimers();
  mocks.invoke.mockReset().mockImplementation(async (name: string) => {
    if (name === "get_update_state") return idle;
    // 预检默认空闲：真实后端永远返回结构化结果，null 会被前端判成「读不到」
    if (name === "update_activity") return { state: "idle", task: "" };
    return null;
  });
  mocks.openUrl.mockReset().mockResolvedValue(undefined);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => { root.unmount(); });
  host.remove();
  mocks.handlers.clear();
  mocks.unavailable.clear();
  vi.useRealTimers();
});

describe("真实更新状态与按钮链", () => {
  it("订阅中断期间读取快照并持续检查策略，恢复后继续接收事件", async () => {
    for (const name of ["update:state", "update:progress", "update:switch-source"]) mocks.unavailable.add(name);
    let forced = true;
    let snapshot = idle;
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return snapshot;
      if (name === "update_policy_verdict" && forced) return { mandatory: true, min: "0.3.0" };
      return null;
    });
    await mount();
    expect(controller.policy?.min).toBe("0.3.0");
    forced = false;
    snapshot = { ...available, phase: "downloading", downloaded: 42 };
    await act(async () => { await vi.advanceTimersByTimeAsync(300_000); });
    expect(controller.policy).toBeNull();
    expect(controller.state.downloaded).toBe(42);
    mocks.unavailable.clear();
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(mocks.handlers.size).toBe(3);
    await emit({ ...available, phase: "staged" });
    expect(controller.state.phase).toBe("staged");
  });

  it("订阅失败不阻止启动检查，卸载后不再重试", async () => {
    mocks.unavailable.add("update:state");
    await mount();
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(mocks.invoke).toHaveBeenCalledWith("check_update", { manual: false });
    await act(async () => { root.render(null); });
    mocks.unavailable.clear();
    mocks.invoke.mockClear();
    await act(async () => { await vi.advanceTimersByTimeAsync(300_000); });
    expect(mocks.handlers.size).toBe(0);
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it("离线恢复不算成功检查，在线复验已有包更新检查时间", async () => {
    await mount();
    for (const offline of [true, false]) {
      await emit({ ...idle, phase: "checking" });
      await emit({ ...available, phase: "verifying" });
      await emit({ ...available, phase: "staged", offline, cached: true });
      expect(controller.lastCheckedAt).toBe(offline ? null : Date.now());
    }
  });
  it("自动预下载明确标记来源，手动下载沿用原命令参数", async () => {
    await mount();
    await emit(available);
    expect(mocks.invoke).toHaveBeenCalledWith("download_update", { version: "0.3.0", automatic: true });
    await emit({ ...available, phase: "downloading" });
    await act(async () => controller.setAutoPreload(false));
    await emit(available);
    await act(async () => controller.download());
    await emit({ ...available, phase: "downloading" });
    await act(async () => controller.setAutoPreload(false));
    expect(mocks.invoke).toHaveBeenCalledWith("download_update", { version: "0.3.0" });
    expect(mocks.invoke).not.toHaveBeenCalledWith("cancel_download");
    expect(localStorage.getItem("timerbox_auto_preload_update")).toBe("false");
  });

  it.each([true, false])("重建窗口后关闭开关由后端按实际来源取消，automatic=%s", async (automatic) => {
    mocks.invoke.mockImplementation(async (name: string) => name === "get_update_state"
      ? { ...available, phase: "downloading", automatic } : null);
    await mount();
    expect(controller.state.phase).toBe("downloading");
    await act(async () => controller.setAutoPreload(false));
    expect(mocks.invoke).toHaveBeenCalledWith("update_preferences", expect.objectContaining({ enabled: false }));
    expect(mocks.invoke).not.toHaveBeenCalledWith("cancel_download");
  });

  it("强制更新也预检活动，拒绝后只允许确认新一轮任务", async () => {
    let id = "A";
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      if (name === "update_policy_verdict") return { mandatory: true, min: "0.3.0", message: "更新" };
      if (name === "update_activity") return { state: "checkin", task: "签到", id };
      if (name === "install_update") { id = "B"; throw "BUSY:checkin:签到"; }
      return null;
    });
    await mount();
    await emit({ ...available, phase: "staged" });
    await click("确认中断并更新");
    await click("确认中断并更新");
    expect(mocks.invoke.mock.calls.filter(([name]) => name === "install_update").map(([,arg]) => arg.confirmed)).toEqual(["A", "B"]);
  });

  it("重启超时后只重启，不重复安装", async () => {
    await mount();
    await emit({ ...available, phase: "ready", error: "未重启" });
    await click("重试重启");
    expect(mocks.invoke).toHaveBeenCalledWith("restart_update", {confirmed: null});
    expect(mocks.invoke.mock.calls.some(([name]) => name === "install_update")).toBe(false);
  });

  it("校验阶段不依赖长度，失败后直接重新下载", async () => {
    await mount();
    await emit({ ...available, phase: "verifying" });
    await act(async () => controller.openPanel());
    expect(host.querySelector("#update-title")?.textContent).toBe("正在校验安装包");
    await emit({ ...available, phase: "error", errorSource: "download", errorKind: "signature" });
    await click("重新下载");
    expect(mocks.invoke).toHaveBeenCalledWith("download_update", {version: "0.3.0"});
  });
  it("预下载一次，取消后同版本不自动重启下载", async () => {
    await mount();
    await emit(available);
    await emit({ ...available, phase: "downloading" });
    await act(async () => controller.cancel());
    await emit(available);
    expect(mocks.invoke.mock.calls.filter(([name]) => name === "download_update")).toHaveLength(1);
    expect(mocks.invoke).not.toHaveBeenCalledWith("install_update", expect.anything());
  });

  it("忽略跨启动生效，设置中的手动检查仍然展示详情", async () => {
    localStorage.setItem("timerbox_ignored_update_version", "0.3.0");
    await mount();
    await emit(available);
    expect(mocks.invoke.mock.calls.some(([name]) => name === "download_update")).toBe(false);
    await act(async () => controller.check());
    expect(host.querySelector("[role=dialog]")).not.toBeNull();
  });

  it("安装失败直接重试同一包，不重新检查或下载", async () => {
    await mount();
    await emit({ ...available, phase: "error", errorKind: "install", errorSource: "install" });
    await click("安装未完成");
    await click("重试安装");
    expect(mocks.invoke).toHaveBeenCalledWith("install_update", { version: "0.3.0", packageId: "pkg-a", confirmed: null });
    expect(mocks.invoke.mock.calls.some(([name]) => name === "check_update")).toBe(false);
  });

  it("任务结束后只提醒，不自动安装", async () => {
    let running = true;
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      if (name === "update_activity") return running ? {state: "checkin", task: "签到", id: "a"} : {state: "idle", task: ""};
      return null;
    });
    await mount();
    await emit({ ...available, phase: "staged" });
    await act(async () => controller.openPanel());
    await click("等它跑完");
    running = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(5100); });
    expect(host.querySelector(".update-actions")?.textContent).toContain("安装并重启");
    expect(mocks.invoke.mock.calls.some(([name]) => name === "install_update")).toBe(false);
  });

  // 0.2.0 的线上缺陷：徽章只在 available/staged 渲染，装的是最新版时
  // 页脚整个按钮都没有，用户找不到「软件更新」。这条守卫按 DOM 断言，
  // 不是文案断言 —— 文案可以改，入口不能消失。
  it("空闲时必须存在更新入口，且带着 data-phase 供样式区分", async () => {
    await mount();
    const badge = host.querySelector(".update-badge");
    expect(badge, "空闲时更新入口消失，用户将无处检查更新").not.toBeNull();
    expect(badge!.getAttribute("data-phase")).toBe("idle");
    expect(host.textContent).toContain("软件更新");
  });

  it("空闲时也有检查入口，后台发现更新不强弹", async () => {
    await mount();
    expect(host.textContent).toContain("软件更新");
    await emit(available);
    expect(host.querySelector(".update-overlay")).toBeNull();
    await click("有新版本 0.3.0");
    expect(host.querySelector(".update-overlay")).not.toBeNull();
  });

  it("首次检查完成之前不显示已经是最新版本", async () => {
    await mount();
    await click("软件更新");
    expect(host.querySelector("#update-title")?.textContent).toBe("软件更新");
    await emit({ ...idle, phase: "checking" });
    await emit(idle);
    expect(host.querySelector("#update-title")?.textContent).toBe("当前已是最新版本");
  });

  it("打开时反向 Tab 留在弹窗内，安装中只保留退出通道", async () => {
    await mount();
    await emit(available);
    await click("有新版本 0.3.0");
    const dialog = host.querySelector<HTMLElement>(".update-card")!;
    const buttons = dialog.querySelectorAll("button");
    buttons.forEach(button => vi.spyOn(button, "getClientRects").mockReturnValue({ length: 1 } as DOMRectList));
    expect(document.activeElement).toBe(dialog);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true }));
    expect(document.activeElement?.textContent).toBe("下载更新");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab" }));
    expect(document.activeElement).toBe(buttons[0]);
    await emit({ ...available, phase: "installing" });
    expect(dialog.querySelector(".update-actions")?.textContent).toBe("退出软件");
    expect(dialog.querySelector(".icon-btn")).toBeNull();
    expect(dialog.querySelector("[role=progressbar]")).not.toBeNull();
  });

  it("说明区是独立滚动块，长内容不会把按钮挤到屏幕外", async () => {
    await mount();
    await emit(available);
    await click("有新版本 0.3.0");

    const body = host.querySelector(".update-body");
    expect(body, "说明区没有独立滚动容器，跨版本时按钮会被推到看不见的地方").not.toBeNull();
    // 键盘也要能滚：容器本身可聚焦，否则只能用鼠标
    expect(body!.getAttribute("tabindex")).toBe("0");
    expect(body!.getAttribute("role")).toBe("region");

    // 按钮与说明区平级，不随说明区一起滚
    const actions = host.querySelector(".update-card .update-actions");
    expect(actions).not.toBeNull();
    expect(body!.contains(actions)).toBe(false);
  });

  it("下载时进度与取消固定在说明区外，校验时不再提示下载速度", async () => {
    await mount();
    await emit(available);
    await click("有新版本 0.3.0");
    const body = host.querySelector(".update-body")!;
    await emit({ ...available, phase: "downloading", downloaded: 20, total: 100 });
    expect(host.querySelector("#update-title")?.textContent).toBe("正在下载更新");
    expect(host.querySelector(".update-actions")?.textContent).toContain("取消下载");
    expect(host.querySelector("[role=progressbar]")?.getAttribute("aria-valuenow")).toBe("20");
    expect(body.querySelector(".update-progress")).toBeNull();
    await emit({ ...available, phase: "downloading", downloaded: 100, total: 100 });
    expect(host.querySelector("#update-title")?.textContent).toBe("正在校验安装包");
    expect(host.textContent).not.toContain("安装并重启");
  });

  it("错误只有一个重试入口，Esc 关闭并归还页脚焦点", async () => {
    await mount();
    await emit({ ...idle, phase: "error", error: "offline", errorKind: "network" });
    const badge = host.querySelector<HTMLButtonElement>(".update-badge")!;
    badge.focus();
    await click("更新检查失败");
    expect(host.querySelectorAll(".update-actions .btn-primary")).toHaveLength(1);
    expect(host.textContent).not.toContain("重新检查");
    expect(host.querySelector(".update-error")?.textContent).toContain("网络不可达");
    await act(async () => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    expect(host.querySelector("[role=dialog]")).toBeNull();
    expect(document.activeElement).toBe(badge);
  });

  it("版本、分类和折叠说明使用清单内容，下载时仍默认展开", async () => {
    await mount();
    const info = { ...available.info!, currentVersion: "0.2.4", body: "### 更新摘要\n简短说明\n### 修复\n- **登录** 恢复窗口\n- 任务列表", date: "2026-12-14" };
    await emit({ ...available, info });
    await click("有新版本 0.3.0");
    expect(host.querySelector(".update-brand")?.textContent).toContain("v0.3.0");
    expect(host.querySelector(".update-head")?.textContent).toContain("2 条更新");
    expect(host.querySelectorAll(".notes-label")).toHaveLength(2);
    expect(host.querySelector(".notes-list strong")?.textContent).toBe("登录");
    expect(host.querySelector(".update-notes-view details")?.hasAttribute("open")).toBe(true);
    await emit({ ...available, info, phase: "downloading" });
    expect(host.querySelector(".update-notes-view details")?.hasAttribute("open")).toBe(true);
  });

  it("已下载后点稍后，同版本重新广播仍不弹窗", async () => {
    await mount();
    await emit({ ...available, phase: "staged", total: 1024 });
    await click("已就绪 v0.3.0");
    await click("稍后更新");
    await emit({ ...available, phase: "staged", cached: true, total: 1024 });
    expect(host.querySelector(".update-overlay")).toBeNull();
    expect(localStorage.getItem("timerbox_ignored_update_version")).toBeNull();
  });

  it("取消下载按钮实际发送 IPC，回到可下载状态仍能重试", async () => {
    await mount();
    await emit(available);
    await click("有新版本 0.3.0");
    await emit({ ...available, phase: "downloading" });
    await click("取消下载");
    expect(mocks.invoke).toHaveBeenCalledWith("cancel_download");
    await emit(available);
    await click("下载更新");
    expect(mocks.invoke).toHaveBeenCalledWith("download_update", { version: "0.3.0" });
  });

  it("强制策略会定期刷新并在撤销后解除遮罩", async () => {
    let forced = true;
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      if (name === "update_policy_verdict" && forced) {
        return { min: "0.3.0", currentVersion: "0.2.0", message: "需要更新" };
      }
      return null;
    });
    await mount();
    expect(host.textContent).toContain("需要更新后才能继续使用");
    expect(host.querySelector(".update-gate .update-brand")?.textContent).toContain("v0.2.0");
    expect(host.textContent).not.toContain("稍后更新");
    await act(async () => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    expect(host.querySelector(".update-gate")).not.toBeNull();
    forced = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(5 * 60 * 1000); });
    expect(host.querySelector(".update-gate")).toBeNull();
  });

  it("错误检查不伪造成功时间，正常完成才记录", async () => {
    await mount();
    await emit({ ...idle, phase: "checking" });
    await emit({ ...idle, phase: "error", error: "网络断开" });
    expect(controller.lastCheckedAt).toBeNull();
    await emit({ ...idle, phase: "checking" });
    await emit(available);
    expect(controller.lastCheckedAt).not.toBeNull();
  });

  it("延迟到达的旧快照不能覆盖已下载事件", async () => {
    let resolveSnapshot!: (state: UpdateState) => void;
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return new Promise<UpdateState>((resolve) => { resolveSnapshot = resolve; });
      return null;
    });
    await mount();
    await emit({ ...available, phase: "staged" });
    await act(async () => { resolveSnapshot(idle); });
    expect(host.textContent).toContain("已就绪 v0.3.0");
  });

  it("自动检查失败会退避，手动检查不被退避拦住", async () => {
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      if (name === "check_update") throw new Error("offline");
      return null;
    });
    await mount();
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    const checkCount = () => mocks.invoke.mock.calls.filter(([name]) => name === "check_update").length;
    expect(checkCount()).toBe(1);
    await act(async () => { window.dispatchEvent(new Event("focus")); });
    expect(checkCount()).toBe(1);
    await act(async () => { controller.check(); });
    expect(checkCount()).toBe(2);
    expect(api.getUpdateState).toBeDefined();
  });

  it("安装撞上正在跑的签到：后果说的是签到的事，不是「云端步数写了一半」", async () => {
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      // Tauri 的命令错误是一串文字，不是 Error
      if (name === "install_update") throw "BUSY:checkin:AgentRouter 签到";
      return null;
    });
    await mount();
    await emit({ ...available, phase: "staged", total: 1024 });
    await click("已就绪 v0.3.0");
    await click("安装并重启");

    expect(host.textContent).toContain("正在执行「AgentRouter 签到」");
    expect(host.textContent).toContain("待核实");
    expect(host.textContent).not.toContain("云端步数");
    // 两条路都在：等，或者明知后果仍要更新
    expect(host.textContent).toContain("等它跑完");
    expect(host.textContent).toContain("仍要更新");
  });

  // 预检的价值就在「点之前」：等用户点了安装再看报错，等于让他先失败一次。
  it("弹框一打开就报出正在跑的任务，主按钮直接变成「仍要更新」", async () => {
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      if (name === "update_activity") return { state: "zepp", task: "每日刷步" };
      return null;
    });
    await mount();
    await emit({ ...available, phase: "staged", total: 1024 });
    await click("已就绪 v0.3.0");
    // 轮询在挂载后异步落地
    await act(async () => { await vi.advanceTimersByTimeAsync(50); });

    expect(host.textContent).toContain("正在执行「每日刷步」");
    expect(host.textContent).toContain("云端步数可能只写了一半");
    expect(document.activeElement?.textContent).toBe("等它跑完");
    expect(host.textContent).toContain("仍要更新");
    expect(host.textContent).not.toContain("安装并重启");
  });

  // 「读不到」必须区别于「空闲」。当成空闲，用户就会看到写着可以更新、
  // 点下去却被后端拒 —— 比什么都不说更糟。
  it("预检读不到状态时说「读不到」，且不把主按钮改成仍要更新", async () => {
    mocks.invoke.mockImplementation(async (name: string) => {
      if (name === "get_update_state") return idle;
      if (name === "update_activity") throw new Error("command not found");
      return null;
    });
    await mount();
    await emit({ ...available, phase: "staged", total: 1024 });
    await click("已就绪 v0.3.0");
    await act(async () => { await vi.advanceTimersByTimeAsync(50); });

    expect(host.textContent).toContain("暂时读不到任务状态");
    expect(host.textContent).toContain("安装并重启");
    expect(host.textContent).not.toContain("仍要更新");
  });

  it("版本在点下载之前被撤回：说「已是最新版本」，不报「更新失败」", async () => {
    await mount();
    await emit({
      ...idle,
      phase: "error",
      error: "这个版本已不再提供，当前已是最新版本",
      errorKind: "up-to-date",
    });
    await click("已是最新");

    expect(host.textContent).toContain("当前已是最新版本");
    expect(host.textContent).not.toContain("更新失败");
    expect(host.textContent).not.toContain("更新清单格式异常");
  });
});
