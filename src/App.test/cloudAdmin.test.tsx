import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import type { CloudAdminOverview } from "../api";
import {
  backend,
  calls,
  click,
  cloudState,
  host,
  mocks,
  mount,
  press,
  setupAppTest,
  settle,
  type,
} from "./harness";

setupAppTest();

function adminOverview(over: Partial<CloudAdminOverview> = {}): CloudAdminOverview {
  return {
    registration: "invite",
    smtp_configured: false,
    key_version: 1,
    tenants: [
      { id: 1, email: "admin@example.com", is_admin: true, status: "active", source: "admin", source_label: "管理员创建", created_at: 1_700_000_000 },
      { id: 2, email: "user@example.com", is_admin: false, status: "active", source: "invite", source_label: "邀请注册", created_at: 1_700_000_100 },
    ],
    sites: [],
    stats: { tenants: 2, active_tenants: 2, new_tenants_7d: 1, devices: 1, active_devices_24h: 1, cloud_tasks: 3, runs_today: 2, runs_7d: 8, successful_runs_7d: 6, failed_runs_7d: 1, attention_runs_7d: 1, due_jobs: 0, oldest_due_seconds: 0, failed_notifications: 0 },
    trends: [{ day: "2026-12-16", tenants: 1, runs: 2, successful_runs: 2, failed_runs: 0 }],
    workers: [{ name: "scheduler", up: true, restarts: 0, errors: 0, last_poll_seconds: 2 }],
    audit: [
      {
        tenant_id: null,
        at: 1_700_000_200,
        actor: "admin@example.com",
        action: "registration.mode",
        detail: "注册方式 → invite",
      },
    ],
    ...over,
  };
}

async function openCloudCenter() {
  await mount();
  await click("云端");
}

async function adminClick(text: string) {
  const button = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin button")].find(
    (item) => item.textContent?.trim() === text,
  );
  expect(button, `管理分区里找不到按钮：${text}`).toBeDefined();
  await press(button, text);
}

async function adminSection(label: string) {
  const button = [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin-nav button")].find(
    (item) => item.textContent?.trim().startsWith(label),
  );
  expect(button, `管理导航里找不到分区：${label}`).toBeDefined();
  await press(button, label);
}

async function choose(selector: string, value: string) {
  const element = host.querySelector<HTMLSelectElement>(selector);
  expect(element, `找不到下拉框：${selector}`).not.toBeNull();
  const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
  await act(async () => {
    setter.call(element!, value);
    element!.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

describe("云端中心管理员分区", () => {
  it("管理导航只保留一个 Tab 落点，方向键浏览时不卸载当前表单", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview();
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    const tabs = [...host.querySelectorAll<HTMLButtonElement>('.cloud-admin-nav [role=tab]')];
    const move = (key: string) => act(async () => {
      document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });
    expect(tabs).toHaveLength(9);
    expect(tabs.filter(tab => tab.tabIndex === 0)).toEqual([tabs[0]]);
    tabs[0].focus();
    await move("ArrowLeft");
    expect(document.activeElement).toBe(tabs[8]);
    await move("ArrowRight");
    expect(document.activeElement).toBe(tabs[0]);
    await move("End");
    expect(document.activeElement).toBe(tabs[8]);
    await move("Home");
    await move("ArrowRight");
    expect(document.activeElement).toBe(tabs[1]);
    // jsdom 不计算网格布局，模拟窄窗第一行四项、第二行五项。
    tabs.forEach((tab, index) => {
      const width = index < 4 ? 150 : 120;
      Object.defineProperties(tab, {
        offsetTop: { value: index < 4 ? 0 : 38 },
        offsetWidth: { value: width },
        offsetLeft: { value: (index < 4 ? index : index - 4) * width },
      });
    });
    await move("ArrowDown");
    expect(document.activeElement).toBe(tabs[5]);
    await move("ArrowUp");
    expect(document.activeElement).toBe(tabs[1]);
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    await press(tabs[1], "用户与邀请");
    expect(tabs.filter(tab => tab.tabIndex === 0)).toEqual([tabs[1]]);
    expect(host.querySelector("#cloud-admin-users")).not.toBeNull();
  });

  it("侧栏选中项跟随管理分区和云端概览切换", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview();
    await openCloudCenter();
    expect(host.querySelectorAll(".sidebar-nav [aria-label=管理]")).toHaveLength(1);
    expect(host.querySelector("#cloud-tab-admin")).toBeNull();
    const active = () => host.querySelector(".sidebar-nav [aria-current=page]");
    const admin = host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label="管理"]');
    await press(admin, "管理");
    expect(active()).toBe(admin);
    expect(host.querySelector("#cloud-tab-admin")).toBeNull();
    await click("云端");
    expect(active()?.classList.contains("cloud-entry")).toBe(true);
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    expect(active()).toBe(admin);
  });

  it("明细报表跟随选中日期和租户，不向网页传递邮箱或本地搜索词", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview({ trends: [
      { day: "2026-12-15", tenants: 1, runs: 3, successful_runs: 2, failed_runs: 1 },
      { day: "2026-12-16", tenants: 1, runs: 2, successful_runs: 2, failed_runs: 0 },
    ] });
    mocks.openUrl.mockReset().mockResolvedValue(undefined);
    await openCloudCenter();
    await click("管理");
    await press(host.querySelector<HTMLButtonElement>(".admin-bars button"), "前一天");
    await adminClick("当日明细");
    const base = "https://timerbox.example.com/admin/report?section=";
    expect(mocks.openUrl).toHaveBeenLastCalledWith(base + "runs&day=2026-12-15");
    for (const button of host.querySelectorAll<HTMLButtonElement>(".admin-queue button[title], .admin-infra button")) {
      await press(button, button.title);
    }
    expect(mocks.openUrl).toHaveBeenCalledWith(base + "jobs&status=due&days=90");
    expect(mocks.openUrl).toHaveBeenCalledWith(base + "notifications&status=failed&days=30");
    expect(mocks.openUrl).toHaveBeenCalledWith(base + "runs&status=failed&days=7");
    await adminSection("用户与邀请");
    await adminClick("审计");
    await type(host.querySelector<HTMLInputElement>('[aria-label="搜索审计"]')!, "admin@example.com");
    await adminClick("近 180 天网页报表");
    expect(mocks.openUrl).toHaveBeenLastCalledWith(base + "audit&days=180&tenant=1");
  });

  it("旧服务缺少统计时不虚报收入和执行次数，保留用户与站点入口", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview({ stats: undefined, trends: [], workers: [] });
    await openCloudCenter();
    await click("管理");
    const summary = host.querySelector(".admin-summary")!;
    expect(summary.textContent).toContain("当前云端未返回运营统计");
    expect(summary.textContent).not.toMatch(/今日执行|实收|NaN|undefined/);
    expect(summary.textContent).toContain("查看用户列表");
    expect(summary.textContent).toContain("暂停或达限站点");
  });

  it("概览按周查看明细，达限站点可以直接回填并编辑", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview({
      trends: Array.from({ length: 14 }, (_, i) => ({ day: "2026-12-" + (10 + i), runs: 20, tenants: i, successful_runs: 18, failed_runs: 2 })),
      sites: [
        { site: "limit.example.test", status: "paused", daily_cap: 37, used_today: 10 },
        { site: "ok.example.test", status: "open", daily_cap: 100, used_today: 10 },
      ],
    });
    await openCloudCenter();
    await click("管理");
    expect(host.querySelector(".admin-day")?.textContent).toContain("新增用户 13");
    await press(host.querySelector<HTMLButtonElement>('[aria-label="前 7 天"]'), "前 7 天");
    expect(host.querySelector(".admin-day")?.textContent).toContain("新增用户 6");
    await press(host.querySelector<HTMLButtonElement>(".admin-queue button"), "站点");
    expect(host.querySelector("#cloud-admin-platform")?.textContent).not.toContain("ok.example.test");
    await adminClick("编辑配额");
    expect(host.querySelector<HTMLInputElement>("#cloud-admin-site")?.value).toBe("limit.example.test");
    expect(host.querySelector<HTMLInputElement>("#cloud-admin-cap")?.value).toBe("37");
    expect(host.querySelector<HTMLSelectElement>("#cloud-admin-site-status")?.value).toBe("paused");
    expect(calls("set_cloud_site_limit")).toHaveLength(0);
  });

  it("首次加载失败时能从错误页重试", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview();
    backend.cloudAdminError = "暂时不可用";
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await settle();
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("重试读取管理信息");
    backend.cloudAdminError = undefined;
    await adminClick("重试读取管理信息");
    await settle();
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("服务运行情况");
    await adminSection("用户与邀请");
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("租户与邀请");
  });

  it("云端提供管理接口时管理员才看到管理分区", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    backend.cloudAdmin = adminOverview();
    await openCloudCenter();
    const tab = host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]');
    expect(tab?.textContent).toBe("管理");
    await press(tab, "管理");
    expect(calls("get_cloud_admin_overview")).toHaveLength(1);
    const page = host.querySelector("#view-cloud")!;
    expect(page.textContent).toContain("近 7 天新增");
    expect(page.textContent).toContain("每日执行 · 1 天");
    expect(page.textContent).toContain("2 次成功 / 1 天");
    expect(page.textContent).toContain("没有到期作业积压");
    expect(page.textContent).toContain("后台循环");
    expect(page.textContent).toContain("任务调度");
    expect(page.textContent).not.toContain("租户与邀请");
    await adminSection("用户与邀请");
    expect(page.textContent).toContain("租户与邀请");
    expect(page.textContent).toContain("user@example.com");
    // 租户行显示注册来源：有服务端 label 用 label，没有则按编码兜底
    expect(page.textContent).toContain("管理员创建");
    expect(page.textContent).toContain("邀请注册");
    await adminSection("平台设置");
    expect(page.textContent).toContain("注册方式");
    expect(page.textContent).toContain("站点配额");
    expect(page.textContent).toContain("密钥轮换");
    await adminSection("安全审计");
    expect(page.textContent).toContain("最近审计");
    expect(page.textContent).toContain("修改注册方式");
    expect(page.textContent).toContain("注册方式 → 邀请制");
    expect(page.textContent).not.toContain("registration.mode");
    expect(page.textContent).not.toContain("当前云端版本尚未提供桌面管理接口");
  });

  it("服务端附带的 label 字段优先于本地映射", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview({
      registration_label: "服务端注册名",
      workers: [{ name: "scheduler", label: "服务端调度器", up: true, restarts: 0, errors: 0, last_poll_seconds: 2 }],
      audit: [{
        tenant_id: null,
        at: 1_700_000_200,
        actor: "admin@example.com",
        action: "registration.mode",
        action_label: "服务端动作",
        detail: "注册方式 → invite",
        detail_label: "服务端详情",
      }],
    });
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await settle();
    const page = host.querySelector("#view-cloud")!;
    expect(page.textContent).toContain("服务端调度器");
    await adminSection("平台设置");
    expect(page.textContent).toContain("当前：服务端注册名");
    await adminSection("安全审计");
    expect(page.textContent).toContain("服务端动作");
    expect(page.textContent).toContain("服务端详情");
  });

  it("旧服务端没有来源 label 时按编码兜底显示中文", async () => {
    backend.cloud = cloudState({ logged_in: true, paired: true, account_email: "admin@example.com", device_id: 1 });
    backend.cloudDashboard = { email: "admin@example.com", is_admin: true, admin_api: true, tasks: [], devices: [], runs: [], jobs: [] };
    backend.cloudAdmin = adminOverview({
      tenants: [
        { id: 1, email: "admin@example.com", is_admin: true, status: "active", source: "admin", created_at: 1_700_000_000 },
        { id: 2, email: "open@example.com", is_admin: false, status: "active", source: "open", created_at: 1_700_000_100 },
        { id: 3, email: "plain@example.com", is_admin: false, status: "active", created_at: 1_700_000_200 },
      ],
    });
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await adminSection("用户与邀请");
    const text = host.querySelector(".cloud-admin")?.textContent ?? "";
    expect(text).toContain("管理员创建");
    expect(text).toContain("开放注册");
  });

  it("普通账号看不到管理分区，也没有旧提示", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "a@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "a@example.com",
      is_admin: false,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    await openCloudCenter();
    expect(host.querySelector('.sidebar-nav [aria-label=管理]')).toBeNull();
    expect(host.querySelector("#view-cloud")?.textContent).not.toContain(
      "当前云端版本尚未提供桌面管理接口",
    );
  });

  it("用户分区支持按邮箱、编号和角色筛选", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    backend.cloudAdmin = adminOverview();
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await adminSection("用户与邀请");

    const search = host.querySelector<HTMLInputElement>(".cloud-admin-search input");
    expect(search).not.toBeNull();
    await type(search!, "管理员");
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("admin@example.com");
    expect(host.querySelector(".cloud-admin")?.textContent).not.toContain("user@example.com");
    expect(host.querySelector(".cloud-admin-count")?.textContent).toBe("1 / 2 个用户");
  });

  it("停留在管理分区时权限消失会回退到概览", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    backend.cloudAdmin = adminOverview();
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await adminSection("用户与邀请");
    expect(host.querySelector("#cloud-panel-admin")).not.toBeNull();

    backend.cloudDashboard = { ...backend.cloudDashboard, is_admin: false };
    const refresh = [...host.querySelectorAll<HTMLButtonElement>("#view-cloud .cloud-admin-panel-head button")].find(
      (item) => item.textContent?.includes("刷新"),
    );
    expect(refresh).toBeDefined();
    await press(refresh, "刷新");
    await settle();
    expect(host.querySelector('.sidebar-nav [aria-label=管理]')).toBeNull();
    expect(host.querySelector("#cloud-panel-overview")).not.toBeNull();
    expect(host.querySelector("#view-cloud")?.textContent).toContain("近期异常");
  });

  it("旧云端没有管理接口时保留说明，并可从桌面打开网页控制台", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    await openCloudCenter();
    expect(host.querySelector('.sidebar-nav [aria-label=管理]')).toBeNull();
    expect(host.querySelector("#view-cloud")?.textContent).toContain("当前云端版本尚未提供桌面管理接口");
    mocks.openUrl.mockReset().mockResolvedValue(undefined);
    await click("打开网页控制台");
    expect(mocks.openUrl).toHaveBeenCalledWith("https://timerbox.example.com/admin");
  });

  it("邀请码只展示一次；封禁需确认；注册方式、站点配额与密钥轮换保存后刷新概览", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    backend.cloudAdmin = adminOverview();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await adminSection("用户与邀请");

    // 邀请码
    await adminClick("生成邀请码");
    expect(calls("create_cloud_invite")).toHaveLength(1);
    const page = host.querySelector(".cloud-admin")!;
    expect(page.textContent).toContain("INVITE88");
    expect(page.textContent).toContain("http://127.0.0.1/join?code=INVITE88");
    expect(page.textContent).toContain("只显示这一次");
    await adminClick("复制链接");
    expect(writeText).toHaveBeenCalledWith("http://127.0.0.1/join?code=INVITE88");
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("已复制");

    await adminClick("账号操作");
    // 封禁：先确认，取消不调用；确认后刷新为已封禁
    await adminClick("封禁");
    expect(host.querySelector("dialog")?.textContent).toContain("封禁 user@example.com？");
    expect(calls("set_cloud_tenant_status")).toHaveLength(0);
    await click("取消");
    await adminClick("封禁");
    await click("确认封禁");
    expect(calls("set_cloud_tenant_status")).toHaveLength(1);
    expect(calls("set_cloud_tenant_status")[0][1]).toEqual({ tenantId: 2, status: "disabled" });
    await settle();
    expect(calls("get_cloud_admin_overview")).toHaveLength(2);
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("已封禁 user@example.com");
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("已封禁");
    await adminClick("解封");
    expect(calls("set_cloud_tenant_status")[1][1]).toEqual({ tenantId: 2, status: "active" });
    await settle();

    // 注册方式：未配 SMTP 时开放注册不可选，保存后刷新
    await adminSection("平台设置");
    expect(
      host.querySelector<HTMLOptionElement>("#cloud-admin-registration option[value='open']")?.disabled,
    ).toBe(true);
    await choose("#cloud-admin-registration", "closed");
    await adminClick("保存");
    expect(calls("set_cloud_registration")).toHaveLength(1);
    expect(calls("set_cloud_registration")[0][1]).toEqual({ mode: "closed" });
    await settle();
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("当前：关闭注册");

    await adminClick("站点配额");
    // 站点配额：提交域名、上限与状态，列表刷新显示
    await type(host.querySelector<HTMLInputElement>("#cloud-admin-site")!, "API.Example.com");
    await type(host.querySelector<HTMLInputElement>("#cloud-admin-cap")!, "500");
    await choose("#cloud-admin-site-status", "paused");
    await adminClick("设置");
    expect(calls("set_cloud_site_limit")).toHaveLength(1);
    expect(calls("set_cloud_site_limit")[0][1]).toEqual({
      site: "API.Example.com",
      dailyCap: 500,
      status: "paused",
    });
    await settle();
    const text = host.querySelector(".cloud-admin")!.textContent ?? "";
    expect(text).toContain("api.example.com");
    expect(text).toContain("每日上限 500 次");
    expect(text).toContain("已暂停");

    // 密钥轮换：确认前不调用，确认后展示结果与新的密钥版本
    await adminClick("密码与密钥");
    await adminClick("轮换密钥");
    expect(host.querySelector("dialog")?.textContent).toContain("轮换云端密钥？");
    expect(calls("rotate_cloud_keys")).toHaveLength(0);
    await click("确认轮换");
    expect(calls("rotate_cloud_keys")).toHaveLength(1);
    await settle();
    const after = host.querySelector(".cloud-admin")!.textContent ?? "";
    expect(after).toContain("已把 0 条密文重新封装到第 2 版密钥");
    expect(after).toContain("当前凭据密钥版本：2");
  });

  it("管理员可重置普通用户密码，临时密码只显示一次并可复制", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    backend.cloudAdmin = adminOverview();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await adminSection("用户与邀请");

    await adminClick("账号操作");
    // 管理员自己没有「重置密码」入口
    expect(
      [...host.querySelectorAll<HTMLButtonElement>(".cloud-admin button")].filter(
        (item) => item.textContent?.trim() === "重置密码",
      ),
    ).toHaveLength(1);
    await adminClick("重置密码");
    expect(host.querySelector("dialog")?.textContent).toContain("重置 user@example.com 的密码？");
    expect(calls("set_cloud_user_password")).toHaveLength(0);
    await click("确认重置");
    expect(calls("set_cloud_user_password")).toHaveLength(1);
    expect(calls("set_cloud_user_password")[0][1]).toEqual({
      tenantId: 2,
      mode: "reset",
      password: "",
    });
    await settle();
    const page = host.querySelector(".cloud-admin")!;
    expect(page.textContent).toContain("user@example.com 的临时密码");
    expect(page.textContent).toContain("Temp-9f3k2");
    await adminClick("复制密码");
    expect(writeText).toHaveBeenCalledWith("Temp-9f3k2");
  });

  it("管理员修改自己的密码后回到登录页", async () => {
    backend.cloud = cloudState({
      logged_in: true,
      paired: true,
      account_email: "admin@example.com",
      device_id: 1,
    });
    backend.cloudDashboard = {
      email: "admin@example.com",
      is_admin: true,
      admin_api: true,
      tasks: [],
      devices: [],
      runs: [],
      jobs: [],
    };
    backend.cloudAdmin = adminOverview();
    await openCloudCenter();
    await press(host.querySelector<HTMLButtonElement>('.sidebar-nav [aria-label=管理]'), "管理");
    await adminSection("平台设置");
    await adminClick("密码与密钥");
    const oldInput = host.querySelector<HTMLInputElement>("#cloud-admin-own-old")!;
    const newInput = host.querySelector<HTMLInputElement>("#cloud-admin-own-new")!;
    await type(oldInput, "old-pass-1234");
    await type(newInput, "short");
    await adminClick("修改密码");
    expect(calls("change_cloud_admin_password")).toHaveLength(0);
    expect(host.querySelector(".cloud-admin")?.textContent).toContain("新密码至少 10 位");

    await type(newInput, "new-pass-1234");
    await adminClick("修改密码");
    expect(calls("change_cloud_admin_password")).toHaveLength(1);
    expect(calls("change_cloud_admin_password")[0][1]).toEqual({
      oldPassword: "old-pass-1234",
      newPassword: "new-pass-1234",
    });
    await settle();
    expect(host.querySelector("#view-cloud")?.textContent).toContain("登录 TimerBox 云端");
    expect(backend.cloud?.logged_in).toBe(false);
  });
});
