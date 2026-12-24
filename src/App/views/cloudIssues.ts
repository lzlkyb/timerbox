/**
 * 云端中心「近期异常」的筛选、忽略与本地持久化。
 *
 * 概览只展示最近 72 小时内、尚未被忽略（本地或云端确认）、且之后没有
 * 更新成功记录的异常；执行记录与调度诊断仍保留完整历史。
 */

export type IssueKind = "run" | "job";

export interface IgnoredIssues {
  run: string[];
  job: string[];
}

export interface IssueRunLike {
  id: string;
  device_id?: number | null;
  task_local_id: string;
  outcome: string;
  created_at: number;
  acked_at?: number | null;
}

export interface IssueJobLike {
  id: string;
  device_id?: number | null;
  task_local_id: string;
  status: string;
  updated_at: number;
  acked_at?: number | null;
}

export interface IssueStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/** 概览提醒只看最近 72 小时；更早的异常沉入执行记录。 */
export const ISSUE_WINDOW_MS = 72 * 3600 * 1000;
export const ISSUE_STORAGE_LIMIT = 300;
export const ISSUE_STORAGE_PREFIX = "timerbox.cloud.issue-dismiss.v1:";
export const EMPTY_IGNORED: IgnoredIssues = { run: [], job: [] };

const RUN_SUCCESS = new Set(["success", "checked", "checked-in", "already-checked-in"]);
const JOB_SUCCESS = new Set(["done"]);

function normalizeStatus(status: string): string {
  return status.replace(/_/g, "-");
}

/** 与云端中心各列表一致的异常状态集合。 */
export function isIssue(status: string): boolean {
  return [
    "failed",
    "needs-auth",
    "uncertain",
    "unconfirmed",
    "needs-verification",
    "refused",
    "retryable",
    "site-rejected",
    "quota-full",
  ].includes(normalizeStatus(status));
}

function isSuccessOutcome(outcome: string): boolean {
  return RUN_SUCCESS.has(normalizeStatus(outcome));
}

function isSuccessJob(status: string): boolean {
  return JOB_SUCCESS.has(normalizeStatus(status));
}

function taskKey(row: { device_id?: number | null; task_local_id: string }): string | null {
  // 旧记录缺设备归属，不能只凭任务 ID 猜测是否同一任务。
  if (row.device_id == null) return null;
  return `${row.device_id}:${row.task_local_id}`;
}

function latestSuccess<R extends { device_id?: number | null; task_local_id: string }>(
  rows: R[],
  isSuccess: (row: R) => boolean,
  at: (row: R) => number,
): Map<string, number> {
  const latest = new Map<string, number>();
  for (const row of rows) {
    if (!isSuccess(row)) continue;
    const key = taskKey(row);
    if (!key) continue;
    const ts = at(row);
    const prev = latest.get(key);
    if (prev == null || ts > prev) latest.set(key, ts);
  }
  return latest;
}

function supersededBySuccess(
  latest: Map<string, number>,
  row: { device_id?: number | null; task_local_id: string },
  ts: number,
): boolean {
  const key = taskKey(row);
  if (!key) return false;
  const doneAt = latest.get(key);
  return doneAt != null && doneAt > ts;
}

/**
 * 概览可见的异常：最近窗口内、未被确认、未被本地忽略、且之后没有成功执行。
 */
export function visibleIssues<R extends IssueRunLike, J extends IssueJobLike>({
  runs,
  jobs,
  ignored = EMPTY_IGNORED,
  now,
  windowMs = ISSUE_WINDOW_MS,
}: {
  runs: R[];
  jobs: J[];
  ignored?: IgnoredIssues;
  now: number;
  windowMs?: number;
}): { runs: R[]; jobs: J[] } {
  const ignoredRun = new Set(ignored.run);
  const ignoredJob = new Set(ignored.job);
  const cutoff = now - windowMs;
  const inWindow = (ts: number) => ts > 0 && ts * 1000 >= cutoff;
  const successRun = latestSuccess(runs, (r) => isSuccessOutcome(r.outcome), (r) => r.created_at);
  const successJob = latestSuccess(jobs, (j) => isSuccessJob(j.status), (j) => j.updated_at);
  return {
    runs: runs.filter(
      (r) =>
        isIssue(r.outcome) &&
        r.acked_at == null &&
        !ignoredRun.has(r.id) &&
        inWindow(r.created_at) &&
        !supersededBySuccess(successRun, r, r.created_at),
    ),
    jobs: jobs.filter(
      (j) =>
        isIssue(j.status) &&
        j.acked_at == null &&
        !ignoredJob.has(j.id) &&
        inWindow(j.updated_at) &&
        !supersededBySuccess(successJob, j, j.updated_at),
    ),
  };
}

/** 新服务端会在每条 run/job 上带 `acked_at`（旧服务端没有该键）。 */
export function serverSupportsIssueAcks(runs: object[], jobs: object[]): boolean {
  return (
    runs.some((row) => Object.prototype.hasOwnProperty.call(row, "acked_at")) ||
    jobs.some((row) => Object.prototype.hasOwnProperty.call(row, "acked_at"))
  );
}

export function issueStorageKey(
  origin: string | null | undefined,
  email: string | null | undefined,
): string {
  const cleanOrigin = (origin ?? "").trim().replace(/\/+$/, "");
  const cleanEmail = (email ?? "").trim();
  if (!cleanOrigin && !cleanEmail) return "";
  return `${ISSUE_STORAGE_PREFIX}${cleanOrigin}:${cleanEmail}`;
}

function uniqueIds(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const out: string[] = [];
  const seen = new Set<string>();
  for (const item of value) {
    if (typeof item !== "string" || !item || seen.has(item)) continue;
    seen.add(item);
    out.push(item);
  }
  return out;
}

/** 去重并限制总条数；超出上限时丢弃最早记录的条目，保留最近忽略的。 */
export function normalizeIgnored(
  value: Partial<IgnoredIssues> | null | undefined,
  limit = ISSUE_STORAGE_LIMIT,
): IgnoredIssues {
  const run = uniqueIds(value?.run);
  const job = uniqueIds(value?.job);
  const overflow = Math.max(0, run.length + job.length - limit);
  if (overflow === 0) return { run, job };
  const dropRun = Math.min(overflow, run.length);
  const remaining = overflow - dropRun;
  return { run: run.slice(dropRun), job: job.slice(remaining) };
}

export function addIgnored(ignored: IgnoredIssues, kind: IssueKind, ids: string[]): IgnoredIssues {
  const next: IgnoredIssues = { run: [...ignored.run], job: [...ignored.job] };
  next[kind] = uniqueIds([...next[kind], ...ids]);
  return normalizeIgnored(next);
}

export function addIgnoredMany(
  ignored: IgnoredIssues,
  items: { kind: IssueKind; id: string }[],
): IgnoredIssues {
  const next: IgnoredIssues = { run: [...ignored.run], job: [...ignored.job] };
  for (const item of items) next[item.kind].push(item.id);
  return normalizeIgnored(next);
}

export function pruneIgnored<R extends { id: string }, J extends { id: string }>(
  ignored: IgnoredIssues,
  runs: R[],
  jobs: J[],
): IgnoredIssues {
  const runIds = new Set(runs.map((r) => r.id));
  const jobIds = new Set(jobs.map((j) => j.id));
  return {
    run: ignored.run.filter((id) => runIds.has(id)),
    job: ignored.job.filter((id) => jobIds.has(id)),
  };
}

export function isIgnored(ignored: IgnoredIssues, kind: IssueKind, id: string): boolean {
  return ignored[kind].includes(id);
}

export function ignoredCount(ignored: IgnoredIssues): number {
  return ignored.run.length + ignored.job.length;
}

export function loadIgnored(
  storage: IssueStorage | null | undefined,
  key: string,
): IgnoredIssues {
  if (!storage || !key) return { run: [], job: [] };
  try {
    const raw = storage.getItem(key);
    if (!raw) return { run: [], job: [] };
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return { run: [], job: [] };
    return normalizeIgnored(parsed as Partial<IgnoredIssues>);
  } catch {
    return { run: [], job: [] };
  }
}

export function saveIgnored(
  storage: IssueStorage | null | undefined,
  key: string,
  ignored: IgnoredIssues,
): void {
  if (!storage || !key) return;
  try {
    storage.setItem(key, JSON.stringify(normalizeIgnored(ignored)));
  } catch {
    // 存储不可用（隐私模式、配额满）时只保留本次会话内的忽略，不影响页面。
  }
}
