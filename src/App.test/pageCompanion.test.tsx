import { act } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { loadReminderRecords } from "../agent/companionReminders";
import { dispatch, getPet } from "../agent/petStore";
import { LOCAL_PREFERENCES_KEY, loadLocalPreferences, saveLocalPreferences } from "../agent/localPreferences";
import { answer, backend, calls, checkin, click, cloudState, config, connection, host, mocks, mount, press, selectSoftware, setupAppTest, signed, status, zepp } from "./harness";

setupAppTest();
beforeEach(() => {
  vi.useFakeTimers();
  localStorage.setItem("timerbox.pet.welcome-day", new Date().toDateString());
});
const advance = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
const sheet = () => host.querySelector<HTMLElement>(".pet-dock .yue-art, #view-plan:not([hidden]) .pet-stage .yue-art")?.dataset.sheet;
const goto = (id: string) => press(host.querySelector('[aria-controls="view-' + id + '"]'), id);

it("首次默认悬浮，旧版省略的关闭值和显式关闭都能跨设置更新保留", () => {
  expect(loadLocalPreferences().floatingPet).toBe(true);
  localStorage.setItem(LOCAL_PREFERENCES_KEY, JSON.stringify({ companionMode: "natural" }));
  expect(loadLocalPreferences().floatingPet).toBe(false);
  saveLocalPreferences({ floatingPet: true });
  saveLocalPreferences({ floatingPet: false });
  saveLocalPreferences({ petScale: 1.2 });
  expect(loadLocalPreferences().floatingPet).toBe(false);
});

it("切页取消前一页反馈，快速返回不重复播放，执行状态跨页优先", async () => {
  await mount();
  await goto("accounts");
  advance(450);
  expect(sheet()).toBe("tilt");
  const previous = host.querySelector(".pet-dock canvas")!;
  await goto("logs");
  expect(previous.isConnected).toBe(false);
  expect(host.querySelectorAll(".pet-dock canvas")).toHaveLength(1);
  advance(450);
  expect(sheet()).toBe("think-read");
  await goto("accounts");
  advance(500);
  expect(sheet()).toBe("idle-loop");
  act(() => dispatch({ type: "enter", state: "executing", now: Date.now() }));
  await goto("settings");
  advance(500);
  expect(sheet()).toBe("working-loop");
  act(() => dispatch({ type: "leave", state: "executing", now: Date.now() }));
  advance(500);
  expect(sheet()).toBe("idle-loop");
});

it("授权异常先关切，空闲再提醒，离开后不在日志页指引授权", async () => {
  saveLocalPreferences({ proactiveReminders: true });
  backend.config = config({ tasks: [checkin], site_connections: [{ ...connection, auth_state: "expired" }] });
  await mount();
  const bounds = vi.spyOn(host.querySelector(".shell-main")!, "getBoundingClientRect").mockReturnValue(new DOMRect(200, 52, 824, 716));
  await goto("accounts");
  advance(500);
  expect(sheet()).toBe("walk-left");
  advance(650);
  expect(sheet()).toBe("concerned");
  advance(3800);
  expect(sheet()).toBe("concerned");
  act(() => { host.querySelector(".pet-dock video")!.dispatchEvent(new Event("ended")); });
  expect(sheet()).toBe("idle-loop");
  advance(3050);
  bounds.mockRestore();
  expect(sheet()).toBe("notice-card");
  expect(host.querySelector(".pet-dock .pet-speech")?.textContent).toContain("授权需检查");
  await goto("logs");
  advance(4300);
  expect(sheet()).not.toBe("point-guide");
  expect(host.querySelector(".pet-dock .pet-speech.is-on")).toBeNull();
  expect(calls("start_site_bind")).toHaveLength(0);
});

it("窄侧栏只显示人物时保留提醒，恢复气泡空间后再提示一次", async () => {
  saveLocalPreferences({ proactiveReminders: true });
  backend.config = config({ tasks: [checkin], site_connections: [{ ...connection, auth_state: "expired" }] });
  await mount();
  await goto("accounts");
  const stage = host.querySelector<HTMLElement>(".pet-dock .pet-stage")!;
  stage.removeAttribute("data-no-space");
  stage.dataset.compact = "alone";
  advance(8000);
  expect(loadReminderRecords()).toHaveLength(0);
  await act(async () => { stage.dataset.compact = "above"; });
  expect(stage.querySelector(".pet-speech.is-on")?.textContent).toContain("授权需检查");
  expect(loadReminderRecords()).toHaveLength(1);
});

it("时间轴收起时不消耗主动提醒，展开后正常展示", async () => {
  saveLocalPreferences({ proactiveReminders: true });
  backend.status = status({ tasks: [{ task_id: zepp.id, next_run_at: Date.now() / 1000 + 180, next_run: "", has_retry: false }] });
  await mount();
  await press(host.querySelector(".timeline-toggle"), "收起时间轴");
  advance(8100);
  expect(loadReminderRecords()).toHaveLength(0);
  await press(host.querySelector(".timeline-toggle"), "展开时间轴");
  advance(8100);
  expect(loadReminderRecords()).toHaveLength(1);
});

it("调度器确认五分钟内有任务才提醒，提醒后接指引，不执行任务", async () => {
  saveLocalPreferences({ proactiveReminders: true });
  backend.status = status({ tasks: [{task_id: zepp.id, next_run_at: Date.now() / 1000 + 180, next_run: "", has_retry: false}] });
  await mount();
  advance(8000);
  expect(sheet()).toBe("notice-card");
  expect(host.querySelector(".pet-speech.is-on")?.textContent).toContain("即将执行");
  advance(4200);
  expect(sheet()).toBe("point-guide");
  expect(calls("run_now")).toHaveLength(0);
});

it("回放只跟随选中的回执，历史成功、待核实、失败不影响当前情绪", async () => {
  const run = { task_id: checkin.id, task_name: "签到", trigger: "本机", results: [], success: 0, failed: 0 };
  backend.logs = [
    { ...run, id: "ok", time: "2026-01-03 08:00:00", checkin: signed },
    { ...run, id: "check", time: "2026-01-02 08:00:00", checkin: { ...signed, outcome: { code: "unconfirmed", detail: "待核实" } } },
    { ...run, id: "fail", time: "2026-01-01 08:00:00", failed: 1 },
  ];
  await mount();
  advance(200);
  expect(sheet()).toBe("celebrate");
  for (const clip of ["wait-confirm", "concerned"]) {
    await press(host.querySelector('[aria-label="上一条"]'), "上一条");
    advance(200);
    expect(sheet()).toBe(clip);
  }
  expect(getPet()).toMatchObject({ mood: null, successCount: 0 });
  expect(host.querySelector(".pet-speech.is-on")).toBeNull();
  await goto("logs");
  advance(500);
  expect(sheet()).toBe("concerned");
});

it.each(["成功", "请求失败", "返回错误状态"])("云端同步真实返回前保持工作，完成后按结果反馈 %s", async result => {
  const ok = result === "成功";
  const initial = cloudState({ logged_in: true, paired: true, device_id: 1 });
  backend.cloud = initial;
  let finish!: () => void;
  mocks.invoke.mockImplementation((name, args) => name === "sync_now"
    ? new Promise((resolve, reject) => {
        finish = () => {
          backend.cloud = { ...initial, last_error: ok ? "" : "设备无法连接" };
          if (result === "请求失败") reject(backend.cloud.last_error);
          else resolve(backend.cloud);
        };
      }) : answer(name, args));
  await mount();
  await goto("cloud");
  await press(host.querySelector('#view-cloud button[title="把本机任务计划同步到云端"]'), "同步");
  expect(sheet()).toBe("working-loop");
  expect(getPet().successCount).toBe(0);
  await act(async () => finish());
  expect(sheet()).toBe(ok ? "celebrate" : "concerned");
  const panel = host.querySelector("#view-cloud")!;
  if (ok) expect(panel.querySelector("[role=status].cloud-msg-success")?.textContent).toBe("同步完成");
  else {
    expect(panel.textContent).not.toContain("同步完成");
    expect(panel.textContent?.split("设备无法连接")).toHaveLength(2);
    expect(panel.querySelector("[role=alert]")?.textContent).toContain("设备无法连接");
  }
});

it("新建提醒只在保存确认后庆祝一次", async () => {
  await mount();
  await click("新建任务");
  await selectSoftware("manual-checkin");
  await click("创建提醒");
  expect(getPet().successCount).toBe(1);
  expect(sheet()).toBe("celebrate");
});

it("调节设置立即反馈，安静陪伴不播切页动作", async () => {
  await mount();
  await goto("settings");
  await click("玥玥陪伴");
  advance(450);
  expect(sheet()).toBe("listen");
  await click("小巧");
  advance(200);
  expect(sheet()).toBe("tilt");
  await click("安静陪伴");
  await click("返回工作区");
  await goto("logs");
  advance(500);
  expect(sheet()).toBe("idle-loop");
});
