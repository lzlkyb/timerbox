import type { AppCloudDashboard } from "./api";

export type CloudTask = AppCloudDashboard["tasks"][number];
export type CloudRun = AppCloudDashboard["runs"][number];
export type CloudJob = AppCloudDashboard["jobs"][number];
export type CloudSnapshot = { task?: CloudTask; run?: CloudRun; job?: CloudJob };
export const taskKey = (device: number | null, id: string) => device + ":" + id;
const activeJob = (job?: CloudJob) => job?.status === "running" || job?.status === "queued";

// local_id 只在单台设备内唯一。旧服务没有返回设备时，不猜测记录归属。
export function snapshots(dashboard: AppCloudDashboard | null) {
  const map = new Map<string, CloudSnapshot>();
  for (const task of dashboard?.tasks ?? []) {
    map.set(taskKey(task.device_id, task.local_id), { task });
  }
  for (const run of dashboard?.runs ?? []) {
    if (run.device_id == null) continue;
    const item = map.get(taskKey(run.device_id, run.task_local_id));
    if (item && (!item.run || item.run.created_at < run.created_at)) item.run = run;
  }
  for (const job of dashboard?.jobs ?? []) {
    if (job.device_id == null) continue;
    const item = map.get(taskKey(job.device_id, job.task_local_id));
    if (!item) continue;
    // 并行时点的旧回执不能解除另一个作业的执行锁。
    if (!item.job || (activeJob(job) !== activeJob(item.job)
      ? activeJob(job) : item.job.updated_at < job.updated_at)) item.job = job;
  }
  return map;
}

export function cloudLabel(status: string) {
  const labels: Record<string, string> = {
    queued: "已排队", running: "执行中", failed: "执行失败", done: "已完成",
    "needs-auth": "需重新授权", uncertain: "结果待核实", checked: "成功", "checked-in": "签到成功",
    "already-checked-in": "已签到", "needs-verification": "结果待核实", unconfirmed: "待确认",
    success: "成功", skipped: "已跳过", retryable: "待重试", deferred: "已延后",
    refused: "站点拒绝", "site-rejected": "站点异常", "quota-full": "配额已用完",
  };
  return labels[status.replace(/_/g, "-")] ?? status;
}

export function cloudProgress(info?: CloudSnapshot) {
  const { job, run } = info ?? {};
  const busy = activeJob(job);
  const current = job && (busy || !run || job.updated_at > run.created_at);
  const status = current ? job.status : run?.outcome;
  const label = status ? cloudLabel(status) : "";
  const uncertain = label === "结果待核实" || label === "待确认";
  const attention = uncertain || ["需重新授权", "执行失败", "待重试", "站点拒绝", "站点异常", "配额已用完"].includes(label);
  const retry = job?.status === "queued" && (job.attempts ?? 0) > 0 && job.run_at ? "重试 " + displayTime(job.run_at) : "";
  return { label, busy, uncertain, attention, retry, detail: current ? job.detail : run?.detail,
    at: current ? job.updated_at : run?.created_at };
}

export function displayTime(ts?: number | null, now = new Date()) {
  if (!ts || ts < 0) return "";
  const date = new Date(ts * 1000);
  const prefix = date.toDateString() === now.toDateString() ? "" : (date.getMonth() + 1) + "月" + date.getDate() + "日 ";
  return prefix + date.toTimeString().slice(0, 5);
}

export function nextCloudTime(ts?: number | null) {
  return ts && ts * 1000 > Date.now() ? displayTime(ts) : "待同步";
}
