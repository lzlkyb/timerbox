import { act } from "react";
import { expect, it, vi } from "vitest";
import { account, checkin, connection, host, press, root, setupAppTest, signed, zepp } from "../App.test/harness";
import type { RunRecord } from "../api";
import TaskCard from "../TaskCard";

setupAppTest();

const day = "2026-12-15";
const failed = { user: "138***1234", success: false, message: "网络请求超时", device: "手环",
  step: 8400, cloud_step: null, elapsed_ms: 3000, from_cache: false };
const success = { ...failed, success: true, message: "已写入", cloud_step: 8400 };
const log: RunRecord = { id: "log", time: day + " 09:00:00", trigger: "手动", task_id: zepp.id,
  task_name: zepp.name, success: 0, failed: 1, results: [failed] };

async function receipt(record: RunRecord, cloudFailure = false) {
  vi.setSystemTime(new Date(day + "T23:00:00"));
  const viewLog = vi.fn();
  const snapshot = cloudFailure ? { run: { id: "current", task_local_id: zepp.id, outcome: "failed",
    trigger: "schedule", detail: "云端连接失败", created_at: Date.now() / 1000 } } : undefined;
  await act(async () => root.render(<TaskCard task={record.checkin ? checkin : { ...zepp, cloud: cloudFailure }}
    record={record} accounts={[account]} connections={[connection]} snapshot={snapshot} running={false}
    receipt={{ selected: true, dock: null, toggle: vi.fn() }} onViewLog={viewLog} onRun={vi.fn()}
    onCommit={vi.fn()} onChangeSchedule={vi.fn()} onRemove={vi.fn()} onNotify={vi.fn()} />));
  const panel = host.querySelector<HTMLElement>(".task-receipt")!;
  return { panel, viewLog, text: panel.textContent };
}

it("失败回执分开显示原因和下一步，移除预测和成功帮助，日志定位到原记录", async () => {
  const { panel, text, viewLog } = await receipt(log);
  expect(panel.querySelector(".receipt-reason")?.textContent).toContain(failed.message);
  expect(panel.querySelector(".receipt-advice")?.textContent).toContain("核对步数");
  expect(text).toContain(log.time);
  expect(text).not.toMatch(/微信运动|明天|下次|计算中|待同步/);
  expect(panel.querySelector(".step-compact")).toBeNull();
  await press(panel.querySelector(".drawer-result button"), "查看执行日志");
  expect(viewLog).toHaveBeenCalledWith(log.id);
  await press(host.querySelector(".task-name"), "编辑");
  expect(host.querySelector(".plan-drawer .receipt-reason")?.textContent).toContain(failed.message);
  expect(host.querySelector(".plan-drawer .drawer-result .step-compact")).toBeNull();
});

it("已校验的成功结果显示实测步数和同步帮助，未校验不提示成功同步", async () => {
  const record = { ...log, success: 1, failed: 0, results: [success] };
  const { text } = await receipt(record);
  expect(text).toContain("回读 8,400 步");
  expect(text).toContain("微信运动");
  const unverified = await receipt({ ...record, results: [{ ...success, cloud_step: null }] });
  expect(unverified.text).toContain("未校验");
  expect(unverified.text).not.toContain("微信运动");
});

it("旧刷步记录的待核实与跳过都不显示失败或签到帮助", async () => {
  const pending = await receipt({ ...log, results: [{ ...failed, message: "结果待核实：回读超时" }] });
  expect(pending.text).toContain("Zepp Life");
  expect(pending.text).not.toMatch(/失败|核对站点|微信运动/);
  const skipped = await receipt({ ...log, failed: 0, results: [{ ...failed, skipped: true, message: "已跳过：达到上限" }] });
  expect(skipped.text).toContain("已跳过");
  expect(skipped.text).not.toMatch(/下一步|微信运动/);
});

it("多账号部分失败同时展示汇总和失败账号", async () => {
  const { text, panel } = await receipt({ ...log, success: 1, results: [success, { ...failed, user: "139***8888" }] });
  expect(text).toContain("成功 1 · 失败 1");
  expect(panel.querySelector(".receipt-reason")?.parentElement?.textContent).toContain("139***8888");
  expect(text).not.toContain("微信运动");
});

it("云端失败优先，旧成功记录独立收起", async () => {
  const { panel } = await receipt({ ...log, success: 1, failed: 0, results: [success] }, true);
  expect(panel.querySelector(".receipt-reason")?.textContent).toContain("云端连接失败");
  const previous = panel.querySelector("details")!;
  expect(previous.open).toBe(false);
  expect(previous.textContent).toContain(log.time);
  expect(panel.textContent).not.toContain("微信运动");
});

it("签到授权失效给出重新授权提示，待核实说明后台核对", async () => {
  const record = { ...log, task_id: checkin.id, task_name: checkin.name, results: [], connection_id: connection.id };
  const result = { ...signed, business_day: day };
  const auth = await receipt({ ...record, checkin: { ...result, outcome: { code: "needs-auth", reason: "登录过期" } } });
  expect(auth.panel.querySelector(".receipt-reason")?.textContent).toContain("登录过期");
  expect(auth.panel.querySelector(".receipt-advice")?.textContent).toContain("重新授权");
  const pending = await receipt({ ...record, checkin: { ...result, outcome: { code: "needs-verification", detail: "提交后断开" } } });
  expect(pending.text).toContain("后台会自动核对站点状态");
  expect(pending.text).not.toMatch(/失败原因|Zepp Life/);
});
