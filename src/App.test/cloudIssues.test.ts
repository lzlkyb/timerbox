import { describe, expect, it } from "vitest";
import type { AppCloudDashboard } from "../api";
import {
  EMPTY_IGNORED,
  ISSUE_STORAGE_LIMIT,
  ISSUE_STORAGE_PREFIX,
  addIgnored,
  ignoredCount,
  isIgnored,
  issueStorageKey,
  loadIgnored,
  pruneIgnored,
  saveIgnored,
  visibleIssues,
} from "../App/views/cloudIssues";

type Run = AppCloudDashboard["runs"][number];
type Job = AppCloudDashboard["jobs"][number];

const NOW = 1_800_000_000_000;
const SEC = Math.floor(NOW / 1000);

const run = (id: string, over: Partial<Run> = {}): Run => ({
  id,
  device_id: 1,
  task_local_id: "zepp-step",
  outcome: "failed",
  detail: "",
  trigger: "schedule",
  created_at: SEC - 60,
  ...over,
});

const job = (id: string, over: Partial<Job> = {}): Job => ({
  id,
  device_id: 1,
  task_local_id: "zepp-step",
  kind: "zepp-step",
  business_day: "2026-12-24",
  status: "failed",
  detail: "",
  trigger: "schedule",
  updated_at: SEC - 60,
  ...over,
});

function memoryStorage() {
  const data = new Map<string, string>();
  return {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value);
    },
  };
}

describe("visibleIssues", () => {
  it("只保留最近 72 小时内、未忽略且服务端未确认的异常", () => {
    const runs = [
      run("fresh"),
      run("edge", { created_at: SEC - 72 * 3600 }),
      run("old", { created_at: SEC - 72 * 3600 - 1 }),
      run("future", { created_at: SEC + 60 }),
      run("acked", { acked_at: SEC - 10 }),
      run("ignored"),
      run("ok", { outcome: "checked", task_local_id: "other-task" }),
    ];
    const jobs = [
      job("job-fresh"),
      job("job-old", { updated_at: SEC - 73 * 3600 }),
      job("job-acked", { acked_at: SEC - 5 }),
      job("job-ignored"),
      job("job-done", { status: "done" }),
    ];
    const out = visibleIssues({
      runs,
      jobs,
      ignored: { run: ["ignored"], job: ["job-ignored"] },
      now: NOW,
    });
    expect(out.runs.map((x) => x.id)).toEqual(["fresh", "edge", "future"]);
    expect(out.jobs.map((x) => x.id)).toEqual(["job-fresh"]);
    expect(ISSUE_STORAGE_LIMIT).toBe(300);
  });

  it("同设备同任务出现更新成功记录后旧异常隐藏，异机或缺少设备不误判", () => {
    const runs = [
      run("old-fail", { created_at: SEC - 600 }),
      run("recovered", { created_at: SEC - 300 }),
      run("recovered-ok", { outcome: "checked", created_at: SEC - 300 }),
      run("new-fail", { created_at: SEC - 100 }),
      run("other-device", { device_id: 2, created_at: SEC - 600 }),
      run("no-device", { device_id: null, created_at: SEC - 600 }),
      run("other-task", { task_local_id: "other", created_at: SEC - 600 }),
    ];
    const jobs = [
      job("old-job", { updated_at: SEC - 600 }),
      job("done-job", { status: "done", updated_at: SEC - 300 }),
      job("new-job", { updated_at: SEC - 100 }),
    ];
    const out = visibleIssues({
      runs,
      jobs,
      ignored: EMPTY_IGNORED,
      now: NOW,
    });
    expect(out.runs.map((x) => x.id)).toEqual(["recovered", "new-fail", "other-device", "no-device", "other-task"]);
    expect(out.jobs.map((x) => x.id)).toEqual(["new-job"]);
  });
});

describe("忽略记录", () => {
  it("按来源和账号分开存储，损坏或形状不对时按空处理", () => {
    const key = issueStorageKey("https://timerbox.example.com/", "a@example.com");
    expect(key).toBe(`${ISSUE_STORAGE_PREFIX}https://timerbox.example.com:a@example.com`);
    expect(issueStorageKey("https://timerbox.example.com", "b@example.com")).not.toBe(key);

    const storage = memoryStorage();
    saveIgnored(storage, key, { run: ["r1", "r1", "r2"], job: ["j1"] });
    expect(loadIgnored(storage, key)).toEqual({ run: ["r1", "r2"], job: ["j1"] });

    storage.setItem(key, "{bad json");
    expect(loadIgnored(storage, key)).toEqual(EMPTY_IGNORED);
    storage.setItem(key, JSON.stringify({ run: [1, "r1"], job: "nope" }));
    expect(loadIgnored(storage, key)).toEqual({ run: ["r1"], job: [] });
    expect(loadIgnored(null, key)).toEqual(EMPTY_IGNORED);
    expect(loadIgnored(storage, "")).toEqual(EMPTY_IGNORED);
  });

  it("去重并限制总条数，保存时按当前列表清理失效 ID", () => {
    const many = Array.from({ length: ISSUE_STORAGE_LIMIT + 5 }, (_, i) => `r${i}`);
    const capped = addIgnored(EMPTY_IGNORED, "run", many);
    expect(capped.run).toHaveLength(ISSUE_STORAGE_LIMIT);
    expect(capped.run[0]).toBe("r5");
    expect(ignoredCount(capped)).toBe(ISSUE_STORAGE_LIMIT);

    const merged = addIgnored({ run: ["r1"], job: ["j1"] }, "run", ["r1", "r2"]);
    expect(merged).toEqual({ run: ["r1", "r2"], job: ["j1"] });
    expect(isIgnored(merged, "run", "r2")).toBe(true);
    expect(isIgnored(merged, "job", "r2")).toBe(false);

    const pruned = pruneIgnored(
      { run: ["r1", "gone"], job: ["j1", "j-gone"] },
      [run("r1")],
      [job("j1")],
    );
    expect(pruned).toEqual({ run: ["r1"], job: ["j1"] });
  });
});
