import type { AppCloudDashboard, PendingCheckin, RunRecord, TaskConfig } from "./api";
import { cloudLabel } from "./api/labels";
import { runVerdict, uncertainStep } from "./执行明细";
import { dayAt } from "./useNow";

export { cloudLabel };

export type CloudTask = AppCloudDashboard["tasks"][number];
export type CloudRun = AppCloudDashboard["runs"][number];

// 只有执行回执包含业务结论。已排队、作业已送达、待核实都不能代替真实结果。
export function cloudVerdict(run: CloudRun) {
  const status = run.outcome.replace(/_/g, "-");
  if (["success", "checked", "checked-in", "already-checked-in"].includes(status)) return true;
  if (["failed", "needs-auth", "site-rejected", "refused", "quota-full"].includes(status)) return false;
  return null;
}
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
    account: current ? undefined : run?.account, day: current ? job.business_day : run?.business_day,
    at: current ? job.updated_at : run?.created_at };
}

// 旧日志没有结构化业务日，用执行时间回退。跨日或换账号后仍能查看原回执。
// `pending` 来自签到账本：用户确认核对过的那一条不再算待处理，卡片恢复「执行」。
export function taskResult(task: TaskConfig, record: RunRecord | undefined, snapshot: CloudSnapshot | undefined,
  account: string | undefined, today: string, pending?: PendingCheckin[]) {
  const info = cloudProgress(snapshot);
  const useCloudResult = task.cloud && !!info.label && (info.busy || !record ||
    (info.at ?? 0) * 1000 > Date.parse(record.time.replace(" ", "T")));
  const verdict = record && runVerdict(record);
  const previousAccount = record?.checkin?.account || (record?.results.length === 1 ? record.results[0].user : "");
  const different = (label?: string | null) => !!account && !!label && label !== account &&
    label !== "Zepp 账号" && label !== "站点账号";
  // 标签可重名，也可在同一绑定内改名。只有旧任务或旧回执缺少标识时才比较标签。
  let accountChanged = different(previousAccount);
  if (task.kind === "site-checkin" && record?.checkin) {
    accountChanged = record.checkin.template_id !== task.template ||
      (record.connection_id ? record.connection_id !== task.connection : accountChanged);
  } else if (task.kind === "daily-checkin" && record?.binding_id && task.binding_id) {
    accountChanged = record.binding_id !== task.binding_id;
  }
  const timezone = task.kind === "daily-checkin" ? "Asia/Shanghai" : snapshot?.task?.timezone;
  const oldDay = record && dayAt(new Date(record.time.replace(" ", "T")), timezone);
  const pendingResult = useCloudResult ? info.uncertain : verdict?.pending;
  const history = useCloudResult ? different(info.account) : accountChanged;
  const sameDay = useCloudResult ? (info.day || dayAt(new Date((info.at ?? 0) * 1000), timezone)) === today
    : record?.checkin ? (record.checkin.business_day || oldDay) === today
    : record?.results.some(r => uncertainStep(r) && !different(r.user) && (r.reading?.business_day || oldDay) === today);
  // 本地签到：只有最新一条回执本身还是「待核实 / 待确认」时才去对应账本登记；
  // 已经出了确定结论（比如重新核对或补跑成功）时，旧登记不能再把卡片拖回待处理。
  const recordDay = record?.checkin ? record.checkin.business_day || oldDay || "" : "";
  const pendingEntry = !useCloudResult && pendingResult && sameDay && record?.checkin && pending
    ? pending.find(p => p.task_id === task.id && p.business_day === recordDay)
    : undefined;
  const acknowledged = !!pendingEntry?.acknowledged;
  const uncertain = !!pendingResult && !history && !!sameDay && !acknowledged;
  const attention = !history && (uncertain || (useCloudResult ? !info.uncertain && info.attention : !!verdict?.failed));
  const summary = acknowledged ? "已核对" : history ? "历史账号记录" : useCloudResult ? info.label : verdict?.summary ?? "尚无记录";
  return { info, useCloudResult, previousAccount, accountChanged, uncertain, attention, summary, acknowledged,
    pendingKey: pendingEntry?.key };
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
