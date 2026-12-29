import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import type { AppConfig, RunRecord } from "../api";
import {
  answer,
  argsOf,
  backend,
  button,
  calls,
  click,
  cloudState,
  config,
  host,
  input,
  mocks,
  mount,
  press,
  settle,
  setupAppTest,
  status,
  toast,
  type,
  zepp,
} from "./harness";

setupAppTest();

function lastArg(name: string): Record<string, unknown> {
  const list = calls(name);
  expect(list.length, `后端没有收到命令：${name}`).toBeGreaterThan(0);
  return list[list.length - 1][1] as Record<string, unknown>;
}

describe("破坏性操作先确认", () => {
  it("移除账号第一次只是待确认，隔一会儿再点才真的移除", async () => {
    backend.config = config({
      accounts: [{ id: "acc-1", user: "a@b.c", password: "", enabled: true }],
    });
    await mount();
    await click("账号");

    vi.useFakeTimers();
    try {
      await press(host.querySelector<HTMLButtonElement>('button[title="移除账号"]'), "移除账号");
      expect(calls("remove_account")).toHaveLength(0);
      expect(button("确认移除")).toBeDefined();

      // 紧接着的第二下不算有意的确认
      await press(button("确认移除"), "确认移除");
      expect(calls("remove_account")).toHaveLength(0);

      await act(async () => { vi.advanceTimersByTime(700); });
      await press(button("确认移除"), "确认移除");
      expect(argsOf("remove_account")).toEqual({ user: "a@b.c" });
      expect(backend.config.accounts).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("清空日志同样要两段确认", async () => {
    const record: RunRecord = {
      id: "r1",
      time: "2026-12-12 09:00:01",
      trigger: "定时",
      task_id: "zepp-step",
      task_name: "刷步",
      results: [],
      success: 1,
      failed: 0,
    };
    backend.logs = [record];
    await mount();
    await click("执行日志");

    vi.useFakeTimers();
    try {
      await click("清空日志");
      expect(calls("clear_logs")).toHaveLength(0);
      expect(button("确认清空")).toBeDefined();

      await press(button("确认清空"), "确认清空");
      expect(calls("clear_logs")).toHaveLength(0);

      await act(async () => { vi.advanceTimersByTime(700); });
      await press(button("确认清空"), "确认清空");
      expect(calls("clear_logs")).toHaveLength(1);
      await settle();
      expect(host.textContent).toContain("还没有执行记录");
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("状态反馈", () => {
  it("单任务执行时只有那张卡显示执行中，其余卡片禁用并说明原因", async () => {
    backend.config = config({
      tasks: [zepp, { ...zepp, id: "zepp-2", name: "第二任务" }],
    });
    backend.status = status({
      running: { task_id: "zepp-step", task_name: "刷步", kind: "zepp-step" },
    });
    await mount();

    const cards = host.querySelectorAll(".task");
    expect(cards).toHaveLength(2);
    const running = cards[0].querySelector<HTMLButtonElement>(".task-actions .btn")!;
    expect(running.textContent).toContain("执行中…");
    expect(running.disabled).toBe(true);
    expect(cards[0].querySelector(".task-actions .spinner")).not.toBeNull();

    const other = cards[1].querySelector<HTMLButtonElement>(".task-actions .btn")!;
    expect(other.textContent?.trim()).toBe("执行");
    expect(other.disabled).toBe(true);
    expect(other.title).toBe("有任务正在执行，请稍候");
  });

  it("配置还没读回来时显示加载占位，不闪空态和 0 计数", async () => {
    let resolveConfig!: (cfg: AppConfig) => void;
    const pending = new Promise<AppConfig>((resolve) => { resolveConfig = resolve; });
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "get_config") return pending;
      return answer(name, args);
    });

    await mount();
    expect(host.querySelector(".app-loading")?.textContent).toContain("正在读取配置");
    expect(host.textContent).not.toContain("还没有任务");
    expect(host.querySelector(".topbar-center-status")?.getAttribute("title")).toContain("正在读取配置");

    await act(async () => { resolveConfig(backend.config); });
    await settle();

    expect(host.querySelector(".app-loading")).toBeNull();
    expect(host.textContent).toContain("刷步");
    expect(host.querySelector(".topbar-center-status")?.getAttribute("title")).toContain("1 项定时计划");
  });

  it("失败提示用 alert 语义与错误样式，和普通提示区分", async () => {
    mocks.invoke.mockImplementation(async (name: string, args: Record<string, unknown>) => {
      if (name === "add_account") throw "磁盘已满";
      return answer(name, args);
    });
    await mount();
    await click("账号");
    await click("添加账号");
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");
    const fields = host.querySelectorAll<HTMLInputElement>('[role="dialog"] input');
    await type(fields[0], "new@example.com");
    await type(fields[1], "secret");
    await click("保存账号");

    const note = host.querySelector<HTMLElement>(".toast-error");
    expect(note?.getAttribute("role")).toBe("alert");
    expect(note?.textContent).toContain("添加失败: 磁盘已满");
    expect(host.querySelector('[role="dialog"]'), "失败后留在弹窗里重试").not.toBeNull();
  });
});

describe("添加账号弹窗", () => {
  it("选签到平台后直接打开对应平台的任务授权表单", async () => {
    await mount();
    await click("账号");
    await click("添加账号");
    const platform = [...host.querySelectorAll<HTMLButtonElement>(".account-add-platforms button")]
      .find((button) => button.querySelector("strong")?.textContent === "WorkBuddy 国际版");
    await press(platform, "WorkBuddy 国际版");

    expect(host.querySelector("#task-create-title")?.textContent).toBe("WorkBuddy 国际版");
    await click("更换平台");
    expect(host.querySelector<HTMLButtonElement>('.create-options button[aria-pressed="true"]')?.value).toBe("workbuddy-ai");
    await click("返回任务");
    expect(host.textContent).toContain("登录 WorkBuddy");
  });

  it("选择网站授权后预选默认站点和登录方式", async () => {
    await mount();
    await click("账号");
    await click("添加账号");
    await press(host.querySelectorAll<HTMLButtonElement>(".account-add-choice")[1], "网站授权");

    expect(host.querySelector('.ed-identity')?.textContent).toContain('浏览器绑定');
    expect(host.querySelector(".checkin-value")?.textContent).toBe("AgentRouter");
    expect(host.querySelector<HTMLButtonElement>('.checkin-form button[aria-pressed="true"]')?.textContent)
      .toBe("GitHub");
  });

  it("打开时有弹窗语义，关闭清空草稿并恢复窗口销毁标记", async () => {
    await mount();
    await click("账号");
    await click("添加账号");

    const dialog = host.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.getAttribute("aria-modal")).toBe("true");
    expect(document.activeElement).toBe(dialog);
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");

    const fields = host.querySelectorAll<HTMLInputElement>('[role="dialog"] input');
    await type(fields[0], "draft@example.com");
    await type(fields[1], "secret");
    expect(lastArg("set_window_dirty").dirty).toBe(true);

    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await settle();
    expect(host.querySelector('[role="dialog"]')).toBeNull();
    expect(lastArg("set_window_dirty").dirty).toBe(false);

    // 再次打开是干净的表单，密码不会留在 state 里
    await click("添加账号");
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");
    const again = host.querySelectorAll<HTMLInputElement>('[role="dialog"] input');
    expect(again[0].value).toBe("");
    expect(again[1].value).toBe("");
  });

  it("添加 Zepp 账号时说明：用 Zepp Life 账号，首次刷步自动绑测试设备，不用去第三方网站", async () => {
    await mount();
    await click("账号");
    await click("添加账号");
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");
    const dialog = host.querySelector('[role="dialog"]')!;
    expect(dialog.textContent).toContain("不是小米账号");
    expect(dialog.textContent).toContain("第三方接入");
    expect(dialog.textContent).toContain("自动绑定一个虚拟测试设备");
    expect(dialog.textContent).toContain("不需要再去第三方网站");
    // 三步引导带勾选框：前两步用户确认，第三步标「软件自动」
    expect(dialog.querySelectorAll('input[type="checkbox"]')).toHaveLength(2);
    expect(dialog.querySelectorAll('input[aria-label="注册 Zepp Life 账号"]')).toHaveLength(1);
    expect(dialog.querySelectorAll('input[aria-label="绑定微信运动"]')).toHaveLength(1);
    expect(dialog.querySelector(".zepp-badge")?.textContent).toBe("软件自动");
  });

  it("添加账号时两步都勾选后保存，不再自动展开新建刷步任务的引导", async () => {
    await mount();
    await click("账号");
    await click("添加账号");
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");
    const dialog = host.querySelector('[role="dialog"]')!;
    const fields = dialog.querySelectorAll<HTMLInputElement>('input:not([type="checkbox"])');
    await type(fields[0], "guide@example.com");
    await type(fields[1], "secret");
    await act(async () => { dialog.querySelector<HTMLInputElement>('input[aria-label="注册 Zepp Life 账号"]')!.click(); });
    await act(async () => { dialog.querySelector<HTMLInputElement>('input[aria-label="绑定微信运动"]')!.click(); });
    await click("保存账号");
    expect(localStorage.getItem("timerbox.zeppStepsAck")).toBe("1");
  });

  it("只勾选一步不算确认完成，不会记住引导已读", async () => {
    await mount();
    await click("账号");
    await click("添加账号");
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");
    const dialog = host.querySelector('[role="dialog"]')!;
    const fields = dialog.querySelectorAll<HTMLInputElement>('input:not([type="checkbox"])');
    await type(fields[0], "guide@example.com");
    await type(fields[1], "secret");
    await act(async () => { dialog.querySelector<HTMLInputElement>('input[aria-label="注册 Zepp Life 账号"]')!.click(); });
    await click("保存账号");
    expect(localStorage.getItem("timerbox.zeppStepsAck")).toBeNull();
  });

  it("提交成功后弹窗关闭，账号出现在列表里", async () => {
    await mount();
    await click("账号");
    await click("添加账号");
    await press(host.querySelector<HTMLButtonElement>(".account-add-choice"), "Zepp Life 刷步账号");
    const fields = host.querySelectorAll<HTMLInputElement>('[role="dialog"] input');
    await type(fields[0], "user@example.com");
    await type(fields[1], "secret");
    await click("保存账号");

    expect(argsOf("add_account")).toEqual({ user: "user@example.com", password: "secret" });
    expect(host.querySelector('[role="dialog"]')).toBeNull();
    expect(host.textContent).toContain("use***.com");
    expect(toast()).toContain("账号已添加");
  });
});

describe("其它入口一致性", () => {
  it("配对码输入框回车即发起连接", async () => {
    await mount();
    await click("设置");
    await click("云端");
    const code = input('input[aria-label="配对码"]');
    await type(code, "abcd2345");
    await act(async () => {
      code.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    await settle();

    expect(argsOf("pair_device")).toMatchObject({ code: "abcd2345" });
  });

  it("云中心二级导航使用 tab 语义，方向键切换并回到顶部", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      email: "a@example.com",
      account_email: "a@example.com",
      device_name: "测试机",
      device_id: 1,
    });
    await mount();
    await click("云端");

    const tablist = host.querySelector('[role="tablist"]');
    expect(tablist).not.toBeNull();
    const tabs = [...host.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    expect(tabs.map((tab) => tab.textContent)).toEqual(["概览", "任务列表", "设备", "执行记录", "调度诊断"]);
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    expect(host.querySelector("#cloud-panel-overview")?.getAttribute("role")).toBe("tabpanel");

    const scroller = host.querySelector<HTMLElement>(".app-main")!;
    scroller.scrollTop = 120;
    await click("设备");
    expect(tabs[2].getAttribute("aria-selected")).toBe("true");
    expect(tabs[0].getAttribute("aria-selected")).toBe("false");
    expect(scroller.scrollTop).toBe(0);
    expect(host.querySelector("#cloud-panel-devices")?.getAttribute("aria-labelledby"))
      .toBe("cloud-tab-devices");

    // 方向键在标签之间移动
    await act(async () => {
      tabs[2].focus();
      tabs[2].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    await settle();
    expect(tabs[3].getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tabs[3]);
  });

  it("空态直接给出下一步动作", async () => {
    backend.config = config({ accounts: [], tasks: [] });
    await mount();
    expect(host.querySelector("#view-plan .day-plot, #view-plan .task-list-toolbar")).toBeNull();
    expect(host.querySelectorAll("#view-plan .btn-primary")).toHaveLength(1);
    expect(host.querySelector("#view-plan .empty .btn-primary")?.textContent).toContain("新建任务");
    expect([...host.querySelectorAll(".trial-shortcuts button")].map(b => b.textContent?.trim())).toEqual(["AI 签到", "步数同步", "手动提醒"]);
    await click("账号");
    expect(host.querySelector("#view-accounts .empty button")?.textContent).toContain("添加账号");
    await click("执行日志");
    expect(host.querySelector("#view-logs .workspace-logs-filter, #view-logs .workspace-export")).toBeNull();
  });
});
