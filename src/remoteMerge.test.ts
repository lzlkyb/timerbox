import { describe, expect, it } from "vitest";
import type { AppConfig, SiteCheckinTask, ZeppStepTask } from "./api";
import { SETTINGS_EDIT, accountEdit, mergeRemote, taskEdit, type PendingEdits } from "./remoteMerge";
import { defaultStepSettings } from "./zeppPlan";

const zepp: ZeppStepTask = {
  id: "zepp-step",
  name: "刷步",
  enabled: true,
  cloud: false,
  schedule: { times: ["08:30"], weekdays: [1], jitter_mins: 0 },
  kind: "zepp-step",
  account_id: "acc-1",
  ...defaultStepSettings(),
  min_step: 100,
  max_step: 200,
  verify: true,
};

const checkin: SiteCheckinTask = {
  id: "site-checkin",
  name: "AgentRouter 签到",
  enabled: true,
  cloud: false,
  schedule: { times: ["09:00"], weekdays: [1], jitter_mins: 0 },
  kind: "site-checkin",
  template: "agentrouter.daily-login",
  connection: "c1",
};

function cfg(over: Partial<AppConfig> = {}): AppConfig {
  return {
    schema: 2,
    accounts: [],
    tasks: [zepp, checkin],
    sleep_gap_secs: 15,
    autostart: true,
    site_connections: [],
    ...over,
  };
}

const editing = (...keys: string[]) => new Set<string>(keys) satisfies PendingEdits;

describe("后台重读配置时不抹掉没提交的输入", () => {
  it("没有在编辑：整份用后端的", () => {
    const remote = cfg({ sleep_gap_secs: 30 });
    expect(mergeRemote(cfg(), remote, new Set())).toBe(remote);
  });

  it("任务名敲到一半：名字留本地的，其余（启不启用）跟后端走", () => {
    const local = cfg({ tasks: [{ ...zepp, name: "敲到一半" }, checkin] });
    // 一次签到跑完，后端把这个任务停用了
    const remote = cfg({ tasks: [{ ...zepp, enabled: false }, checkin] });

    const next = mergeRemote(local, remote, editing(taskEdit("zepp-step")));

    expect(next.tasks[0]).toMatchObject({ name: "敲到一半", enabled: false });
    // 没在编辑的任务不受影响
    expect(next.tasks[1]).toBe(remote.tasks[1]);
  });

  it("刷步任务的账号、步数区间与回读开关也算没提交的输入", () => {
    const mine = { ...zepp, account_id: "acc-2", min_step: 500, max_step: 900, verify: false, schedule: { ...zepp.schedule, times: ["07:00"] } };
    const next = mergeRemote(cfg({ tasks: [mine, checkin] }), cfg(), editing(taskEdit("zepp-step")));

    expect(next.tasks[0]).toMatchObject({ account_id: "acc-2", min_step: 500, max_step: 900, verify: false, schedule: { times: ["07:00"] } });
  });

  it("签到任务只留名字和时间表，授权引用用后端的", () => {
    const local = cfg({ tasks: [zepp, { ...checkin, name: "改了个名" }] });
    // 重新绑定之后，任务指向了新的授权
    const remote = cfg({ tasks: [zepp, { ...checkin, connection: "c9" }] });

    const next = mergeRemote(local, remote, editing(taskEdit("site-checkin")));

    expect(next.tasks[1]).toMatchObject({ name: "改了个名", connection: "c9" });
  });

  it("密码敲到一半：后端读回来的永远是空串，要留本地敲的那个", () => {
    const user = "+8613800138000";
    const local = cfg({ accounts: [{ id: "acc-1", user, password: "new-secret", enabled: true }] });
    const remote = cfg({ accounts: [{ id: "acc-1", user, password: "", enabled: false }] });

    const next = mergeRemote(local, remote, editing(accountEdit(user)));

    expect(next.accounts[0]).toEqual({ id: "acc-1", user, password: "new-secret", enabled: false });
  });

  it("没在改的账号不保留密码", () => {
    const user = "+8613800138000";
    const local = cfg({ accounts: [{ id: "acc-1", user, password: "new-secret", enabled: true }] });
    const remote = cfg({ accounts: [{ id: "acc-1", user, password: "", enabled: true }] });

    const next = mergeRemote(local, remote, editing(taskEdit("zepp-step")));

    expect(next.accounts[0].password).toBe("");
  });

  it("设置页的账号间隔没提交时留本地的", () => {
    expect(mergeRemote({ ...cfg(), sleep_gap_secs: 45 }, cfg(), editing(SETTINGS_EDIT)).sleep_gap_secs).toBe(45);
  });

  it("提交之后就整份用后端的", () => {
    const local = cfg({ tasks: [{ ...zepp, name: "已经保存了" }, checkin] });
    const remote = cfg({ tasks: [{ ...zepp, name: "保存后的名字" }, checkin] });
    // 提交会清空「没提交」的记录
    expect(mergeRemote(local, remote, new Set())).toBe(remote);
  });

  it("后端新增的任务、删掉的账号都照常出现与消失", () => {
    const user = "+8613800138000";
    const local = cfg({ accounts: [{ id: "acc-1", user, password: "x", enabled: true }] });
    const added: SiteCheckinTask = { ...checkin, id: "site-checkin-2", name: "另一个" };

    const next = mergeRemote(local, cfg({ tasks: [zepp, checkin, added] }), editing(accountEdit(user)));

    expect(next.tasks.map((t) => t.id)).toEqual(["zepp-step", "site-checkin", "site-checkin-2"]);
    expect(next.accounts).toEqual([]);
  });

  it("任务的类型都变了，没什么可叠的，整张卡片用后端的", () => {
    const local = cfg({ tasks: [{ ...zepp, name: "敲到一半" }, checkin] });
    const remote = cfg({ tasks: [checkin, checkin] });

    const next = mergeRemote(local, remote, editing(taskEdit("zepp-step")));

    expect(next.tasks[0]).toBe(remote.tasks[0]);
  });
});
