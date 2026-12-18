import {
  KIND_LABEL,
  api,
  type AppConfig,
  type DailyBinding,
  type SiteCheckinTask,
  type SiteConnection,
  type SiteTemplate,
  type Status,
  type TaskKind,
  type UnverifiedDay,
} from "../api";
import { useTwoStep } from "../useTwoStep";
import type { NewCheckin } from "./meta";
import type { TaskCreatePlan } from "./views/TaskCreateModal";
import type { Notify } from "./useToast";

interface Deps {
  cfg: AppConfig;
  status: Status | null;
  templates: SiteTemplate[];
  setTemplates: (list: SiteTemplate[]) => void;
  newCheckin: NewCheckin | null;
  setNewCheckin: (value: NewCheckin | null) => void;
  setShowAddTask: (value: boolean) => void;
  notify: Notify;
  loadAll: () => Promise<void>;
  refreshStatus: () => Promise<void>;
  checkinForm: React.RefObject<HTMLFormElement | null>;
}

/** 签到相关的动作：新建任务、绑定/重新授权、解除授权、核对结果 */
export function useSiteActions({
  cfg,
  status,
  templates,
  setTemplates,
  newCheckin,
  setNewCheckin,
  setShowAddTask,
  notify,
  loadAll,
  refreshStatus,
  checkinForm,
}: Deps) {
  async function addTask(kind: TaskKind, site?: string, binding?: DailyBinding, plan?: TaskCreatePlan) {
    // 签到要先绑定站点账号：任务在绑定成功之后才建
    if (kind === "site-checkin") {
      if (templates.length === 0) {
        notify("签到模板还没有加载出来，请稍后再试", "error");
        api.listCheckinTemplates().then(setTemplates).catch(() => {});
        return;
      }
      const first = templates[0];
      setNewCheckin(
        newCheckin
          ? { template: newCheckin.template, method: newCheckin.method }
          : { template: first.id, method: first.methods[0]?.id ?? "" },
      );
      return;
    }
    setNewCheckin(null);
    try {
      const ids =
        kind === "daily-checkin" && binding ? [await api.bindDaily(binding, plan)]
          : kind === "manual-checkin" ? [await api.addManualCheckin(site ?? "", plan)]
            : kind === "zepp-step" && plan?.account_ids?.length
              ? await api.addZeppTasks(plan.name ?? "", { schedule: plan.schedule, account_ids: plan.account_ids, ...(plan.zepp ? { zepp: plan.zepp } : {}) })
              : [await api.addTask("", kind, plan)];
      await loadAll();
      setShowAddTask(false);
      notify(
        kind === "daily-checkin" ? "账号授权已验证，任务已保存"
          : kind === "zepp-step" && ids.length > 1 ? `已添加 ${ids.length} 条刷步任务，每个账号一条`
            : `已添加「${KIND_LABEL[kind]}」任务`,
      );
      return ids[0];
    } catch (e) {
      notify(`添加任务失败: ${e}`, "error");
    }
  }

  /** 打开专用浏览器窗口做站点登录。进度靠 status.binding 显示，结果经事件回来。 */
  async function startBind(
    template: string,
    method: string,
    opts: { connection?: string; task?: string; newTask?: boolean; origin?: string; plan?: TaskCreatePlan } = {},
  ): Promise<boolean> {
    try {
      await api.startSiteBind(template, method, opts);
      // 后端已记下「绑定进行中」，状态条里就有横幅
      await refreshStatus();
      return true;
    } catch (e) {
      notify(`无法开始绑定: ${e}`, "error");
      return false;
    }
  }

  /**
   * 提交签到绑定表单。新建任务的，任务由后端随授权记录一起建（不靠完成事件）；
   * 从任务卡片进来的，把那个任务指向新的授权。
   */
  async function createCheckin(plan?: TaskCreatePlan) {
    const tpl = templates.find((t) => t.id === newCheckin?.template);
    const method =
      tpl?.methods.find((m) => m.id === newCheckin?.method) ?? tpl?.methods[0];
    if (!tpl || !method) return;
    const task = newCheckin?.task;
    const origin = newCheckin?.origin;
    // 没开始成（比如已有一个绑定在进行）：表单留着，选到一半的东西不丢
    if (
      !(await startBind(
        tpl.id,
        method.id,
        task ? { task, origin } : { newTask: true, origin, plan },
      ))
    )
      return;
    setNewCheckin(null);
    setShowAddTask(false);
  }

  /** 从任务卡片进来：待授权的重新绑定，失效的重新登录（必须还是同一个账号）。 */
  function bindFromTask(task: SiteCheckinTask, mode: "bind" | "reauth") {
    if (status?.binding) {
      notify("已有账号绑定正在进行", "error");
      return;
    }
    const tpl = templates.find((t) => t.id === task.template);
    if (!tpl) {
      notify("找不到这个站点的模板", "error");
      return;
    }
    // 重新登录必须是同一个账号，沿用上次的登录方式；模板已经不带这个方式时退回第一种
    const preferred =
      mode === "reauth"
        ? cfg.site_connections.find((c) => c.id === task.connection)?.login_method
        : undefined;
    const method = tpl.methods.some((m) => m.id === preferred)
      ? preferred
      : tpl.methods[0]?.id;
    if (!method) {
      notify("找不到这个站点的登录方式", "error");
      return;
    }
    // 重新绑定的是新账号：站点有好几种登录方式时让用户自己挑，不替他定第一种
    if (mode === "bind" && tpl.methods.length > 1) {
      setNewCheckin({ template: tpl.id, method, task: task.id });
      setShowAddTask(true);
      checkinForm.current?.scrollIntoView({ block: "center" });
      return;
    }
    void startBind(
      tpl.id,
      method,
      mode === "reauth"
        ? { connection: task.connection, task: task.id }
        : { task: task.id },
    );
  }

  async function cancelBind() {
    try {
      await api.cancelSiteBind();
    } catch (e) {
      notify(`取消失败: ${e}`, "error");
    }
  }

  async function unbindSite(task: SiteCheckinTask) {
    try {
      await api.unbindSiteAccount(task.connection);
      await loadAll();
      notify(`已解除「${task.name}」的站点授权，任务保留为待授权`);
    } catch (e) {
      notify(`解除授权失败: ${e}`, "error");
    }
  }

  async function acknowledge(day: UnverifiedDay) {
    try {
      await api.acknowledgeCheckin(day.key);
      await refreshStatus();
      notify(`已记下：${day.site} ${day.business_day} 的签到核对过了`);
    } catch (e) {
      notify(`没有记下核对结果: ${e}`, "error");
    }
  }

  async function createTaskFor(connection: SiteConnection) {
    try {
      await api.addCheckinTask(connection.template, connection.id);
      await loadAll();
      const site = templates.find((t) => t.id === connection.template)?.label ?? connection.template;
      notify(`已创建「${site} 签到」任务`);
    } catch (e) {
      notify(`创建签到任务失败: ${e}`, "error");
    }
  }

  const [confirmRemoveConnection, tapRemoveConnection] = useTwoStep<string>();

  async function removeConnection(connection: SiteConnection) {
    const tap = tapRemoveConnection(connection.id);
    if (tap === "arm") {
      notify("再点一次以确认解除授权：浏览器里的站点登录会一并清除");
      return;
    }
    if (tap === "ignored") return;
    try {
      await api.unbindSiteAccount(connection.id);
      await loadAll();
      notify("已解除站点授权");
    } catch (e) {
      notify(`解除授权失败: ${e}`, "error");
    }
  }

  return {
    addTask,
    createCheckin,
    bindFromTask,
    cancelBind,
    unbindSite,
    acknowledge,
    createTaskFor,
    removeConnection,
    confirmRemoveConnection,
  };
}
