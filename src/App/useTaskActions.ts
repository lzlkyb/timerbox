import { api, type AppConfig, type Schedule, type TaskConfig, type TaskPatch } from "../api";
import { normalizeConfig } from "../normalize";
import { SETTINGS_EDIT, taskEdit, type PendingEdits } from "../remoteMerge";
import { useTwoStep } from "../useTwoStep";
import { useRef } from "react";
import type { Notify } from "./useToast";

export function triggerMessage(status: string, name?: string) {
  const subject = name ? "「" + name + "」" : "云端任务";
  const messages: Record<string, string> = {
    queued: subject + "已排进云端队列",
    already_queued: subject + "今天已经在队列中",
    already_done: subject + "今天已经执行过",
    quota_full: "今天的云端执行次数已用完",
    not_cloud: "这项任务当前不由云端执行",
  };
  return messages[status] ?? "云端返回未知状态：" + status;
}

interface Deps {
  cfg: AppConfig;
  setCfg: React.Dispatch<React.SetStateAction<AppConfig>>;
  unsaved: React.RefObject<PendingEdits>;
  notify: Notify;
  loadAll: () => Promise<void>;
  refreshStatus: () => Promise<void>;
  running: boolean;
  setPendingRun: React.Dispatch<React.SetStateAction<string | null>>;
}

/** 任务卡上的动作：改配置、删任务、跑一次、开关云端执行；外加两个设置项 */
export function useTaskActions({
  cfg,
  setCfg,
  unsaved,
  notify,
  loadAll,
  refreshStatus,
  running,
  setPendingRun,
}: Deps) {
  // patchTask 之后紧接着发生的失焦保存，可能还没等 React 重新渲染。
  // 用同步镜像读最新草稿，避免把异步写盘放进 setState updater。
  const cfgRef = useRef(cfg);
  cfgRef.current = cfg;
  const cfgRevision = useRef(0);
  const persistQueue = useRef(Promise.resolve());

  function setLocalCfg(next: AppConfig) {
    cfgRef.current = next;
    cfgRevision.current += 1;
    setCfg(next);
  }

  /** 保存配置。失败要回滚界面，否则显示与磁盘不一致 */
  function persist(next: AppConfig): Promise<boolean> {
    const operation = persistQueue.current.then(async () => {
      const safe = normalizeConfig(next);
      try {
        await api.saveConfig(safe);
        cfgRef.current = safe;
        setCfg(safe);
        await refreshStatus();
        return true;
      } catch (e) {
        notify(`保存失败: ${e}`, "error");
        await loadAll();
        return false;
      }
    });
    // 每个操作自己返回成功或失败，后续保存仍要继续排队。
    persistQueue.current = operation.then(() => undefined, () => undefined);
    return operation;
  }

  function patchTask(id: string, patch: TaskPatch) {
    // 这个任务上开始有没提交的输入了：后台重读配置时要留住它
    unsaved.current.add(taskEdit(id));
    const next = {
      ...cfgRef.current,
      tasks: cfgRef.current.tasks.map((t) => (t.id === id ? { ...t, ...patch } : t)),
    };
    setLocalCfg(next);
  }

  function patchSchedule(id: string, patch: Partial<Schedule>) {
    unsaved.current.add(taskEdit(id));
    const next = {
      ...cfgRef.current,
      tasks: cfgRef.current.tasks.map((t) =>
        t.id === id ? { ...t, schedule: { ...t.schedule, ...patch } } : t
      ),
    };
    setLocalCfg(next);
  }

  function commitCfg(taskDraft?: TaskConfig): Promise<boolean> {
    if (taskDraft) {
      const next = {
        ...cfgRef.current,
        tasks: cfgRef.current.tasks.map((task) => task.id === taskDraft.id ? taskDraft : task),
      };
      unsaved.current.delete(taskEdit(taskDraft.id));
      return persist(next);
    }
    const revision = cfgRevision.current;
    const next = cfgRef.current;
    return persist(next).then((ok) => {
      // 保存期间如果又改了字段，不能把新改动的保护标记一起清掉。
      if (ok && revision === cfgRevision.current) unsaved.current.clear();
      return ok;
    });
  }

  // 两段式确认的删除：第一次点只是进入待确认，第二次（隔一小会儿的）才真删。
  // 比 window.confirm 温和，也不会像原生弹窗那样在 Tauri 里阻塞主线程。
  const [confirmRemove, tapRemove] = useTwoStep<string>();

  async function removeTask(t: TaskConfig) {
    const tap = tapRemove(t.id);
    if (tap === "arm") {
      notify(`再点一次「删除」以确认移除「${t.name}」`);
      return;
    }
    if (tap === "ignored") return;
    try {
      await api.removeTask(t.id);
      await loadAll();
      // 删掉任务不等于解除授权：那是另一次有意的操作（会清掉浏览器里的登录）。
      // 留下的授权在任务列表底下看得到，也解除得了。
      notify(`已删除「${t.name}」${t.kind === "site-checkin" ? "，它的站点授权还留着，可在下方解除" : ""}`);
    } catch (e) {
      notify(`删除失败: ${e}`, "error");
    }
  }

  /** 点了「执行」：后端把这次运行登记上之前，先由界面占着「执行中」，挡住重复触发 */
  function holdRunning(taskId: string | null) {
    const token = taskId ?? "*";
    setPendingRun(token);
    // 兜底：事件和状态都没回来时，别让「执行中…」一直卡着
    window.setTimeout(() => setPendingRun((cur) => (cur === token ? null : cur)), 15_000);
  }

  async function runTask(t: TaskConfig, force = false) {
    if (running) return;
    if (t.cloud) {
      try {
        const { status } = await api.triggerCloudTask(t.id);
        notify(triggerMessage(status, t.name));
      } catch (e) {
        notify("云端触发失败: " + e, "error");
      }
      return;
    }
    holdRunning(t.id);
    try {
      await api.runTask(t.id, force);
    } catch (e) {
      setPendingRun((cur) => (cur === t.id ? null : cur));
      notify(`触发失败: ${e}`, "error");
    }
  }

  async function doRunAll(ids: string[]) {
    if (running) return;
    holdRunning(null);
    try {
      await api.runNow(ids);
    } catch (e) {
      setPendingRun((cur) => (cur === "*" ? null : cur));
      notify(`触发失败: ${e}`, "error");
    }
  }

  /**
   * 开关「由云端执行」。没成时把后端的原因原样抛给任务卡 —— 原因要留在卡片上，
   * 不走一闪而过的 toast。关闭时哪怕云端删凭据没成，本地也已改回，所以照样重读配置。
   */
  async function setTaskCloud(t: TaskConfig, enabled: boolean) {
    try {
      await api.setTaskCloud(t.id, enabled);
    } catch (e) {
      await loadAll();
      throw e;
    }
    await loadAll();
    notify(
      enabled
        ? `「${t.name}」改由云端执行，这台电脑上不再运行`
        : `「${t.name}」改回在这台电脑上执行`,
    );
  }

  /** 账号间隔改了但还没提交：先记一笔，等离开输入框再落盘 */
  function changeGap(raw: string) {
    unsaved.current.add(SETTINGS_EDIT);
    setLocalCfg({
      ...cfgRef.current,
      sleep_gap_secs: Number(raw === "" ? cfgRef.current.sleep_gap_secs : raw) || 0,
    });
  }

  /** 自启开关以配置为唯一真相：后端会同步写注册表并落盘，失败要回滚界面 */
  async function toggleAutostart(v: boolean) {
    const prev = cfgRef.current.autostart;
    setLocalCfg({ ...cfgRef.current, autostart: v });
    try {
      await api.setAutostart(v);
      notify(v ? "已开启开机自启" : "已关闭开机自启");
    } catch (e) {
      setLocalCfg({ ...cfgRef.current, autostart: prev });
      notify(`开机自启设置失败: ${e}`, "error");
    }
  }

  return {
    confirmRemove,
    patchTask,
    patchSchedule,
    commitCfg,
    removeTask,
    runTask,
    doRunAll,
    setTaskCloud,
    changeGap,
    toggleAutostart,
    setTaskNotifications: (enabled: boolean) => persist({ ...cfgRef.current, task_notifications: enabled }),
  };
}
