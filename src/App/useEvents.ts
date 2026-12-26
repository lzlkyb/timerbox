import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type BindComplete } from "../api";
import { taskSaved } from "../TaskEditor/EditorYue";
import { runState } from "../activity";
import { runSummary } from "../执行明细";
import { checkinLabel } from "../checkin";
import { dispatch as petEvent } from "../agent/petStore";
import type { LiveResult } from "./meta";
import type { AppData } from "./useAppData";
import type { Notify } from "./useToast";
import { cloudProgress, cloudVerdict, snapshots } from "../planState";
import type { CloudCtl } from "./useCloud";

/** cloud-runs 也会由开机补拉触发，且没有结果载荷。只比较同一会话中相邻的已校验快照。 */
export function useCloudFeedback({ dashboard, dashboardError }: CloudCtl) {
  const previous = useRef<typeof dashboard>(null);
  useEffect(() => {
    const before = previous.current;
    previous.current = dashboardError ? null : dashboard;
    if (!dashboard || dashboardError || !before || before.email !== dashboard.email) return;
    const prior = snapshots(before);
    let result: boolean | null = null;
    for (const [key, item] of snapshots(dashboard)) {
      const old = prior.get(key);
      const { run, task } = item;
      if (!run || task?.executor !== "cloud" || old?.task?.executor !== "cloud" || run.acked_at) continue;
      if (old.run && (run.created_at < old.run.created_at || (old.run.id === run.id && old.run.outcome === run.outcome))) continue;
      const progress = cloudProgress(item);
      if (progress.busy || progress.at !== run.created_at) continue;
      const ok = cloudVerdict(run);
      if (ok === null) continue;
      result = ok;
      if (!ok) break;
    }
    if (result !== null) petEvent({ type: "result", ok: result, now: Date.now() });
  }, [dashboard, dashboardError]);
}

/**
 * 后端事件的订阅：运行开始/结束、绑定完成、云端代跑结果、设备被吊销。
 * 界面不自己推断「跑没跑完」，只按后端的登记刷新。
 */
export function useEvents(
  notify: Notify,
  data: AppData,
  /** useCloud().reload，稳定引用：cloud 整个对象每帧都变，放进依赖会反复重订阅 */
  cloudReload: () => void,
) {
  const { loadAll, refreshConfig, refreshStatus, refreshLogs, setTemplates } = data;

  // 后端按任务发事件。等登记清空且没有紧跟的新任务，再给整批一次反馈。
  const [batch, setBatch] = useState<{ finished: boolean; ok: boolean | null } | null>(null);
  const running = !!data.status?.running;
  useEffect(() => {
    if (running || batch) petEvent({ type: "enter", state: "executing", source: "local", now: Date.now() });
    else petEvent({ type: "leave", state: "executing", source: "local", now: Date.now() });
    if (running || !batch?.finished) return;
    const timer = window.setTimeout(() => {
      setBatch(null);
      if (batch.ok !== null) petEvent({ type: "result", ok: batch.ok, now: Date.now() });
    }, 650);
    return () => window.clearTimeout(timer);
  }, [batch, running]);

  /** 绑定结束：成败都会改界面状态（授权、任务的启用与否），配置重新读一遍。 */
  const onBindComplete = useCallback(
    async (p: BindComplete) => {
      const next = await refreshConfig();
      await refreshStatus();
      await refreshLogs();
      if (!p.ok) {
        notify(`绑定没有完成：${p.error ?? "未知原因"}`, "error");
        return;
      }
      const label = p.receipt ? ` · ${checkinLabel(p.receipt)}` : "";
      if (p.created) {
        if (p.task && next?.tasks.some(t => t.id === p.task) && !next.handoffs?.[p.task]?.pending) taskSaved();
        const note =
          p.receipt?.code === "checked-in"
            ? "，首次登录已领到今天的额度"
            : p.captured === false
              ? "（未捕获到授权回调，只确认了站点已登录）"
              : "";
        notify(`已创建「${p.site} 签到」任务${note}${label}`);
        return;
      }
      const task = p.task ? next?.tasks.find((t) => t.id === p.task) : undefined;
      const who = `「${p.site}」${p.reauth ? "已重新授权" : "已绑定"} ${p.account ?? ""}${label}`;
      // 只有「被应用暂停」的任务会随绑定恢复。用户自己关掉的还是关着的：
      // 不说一声，他会以为绑定没生效。
      const stillPaused = task && !task.enabled ? `。「${task.name}」仍是暂停状态，确认无误后请手动打开` : "";
      notify(`${who}${stillPaused}`);
    },
    [refreshConfig, refreshStatus, refreshLogs, notify],
  );

  useEffect(() => {
    loadAll();
    // 站点模板是内置数据，读一次就够
    api.listCheckinTemplates().then(setTemplates).catch((e) => notify(`读取签到模板失败: ${e}`, "error"));
    // 跑没跑完只看后端的登记：占位由 refreshStatus 在「没有任务在跑」时撤，
    // 这样一个接一个跑的多任务之间不会闪一下「没在跑」
    const offStart = listen("run-start", () => {
      // 玥玥跟着进入「执行中」，直到后端登记完这一轮
      setBatch(previous => ({ finished: false, ok: previous?.ok ?? null }));
      refreshStatus();
    });
    const offDone = listen("run-complete", (event) => {
      const p = event.payload as LiveResult;
      const state = runState(p);
      setBatch(previous => ({ finished: true, ok: state === "attention" || previous?.ok === false
        ? false : state === "done" ? true : previous?.ok ?? null }));
      const who = p.task_name ? "「" + p.task_name + "」" : "";
      const account = p.checkin?.account || (p.results?.length === 1 ? p.results[0].user : "");
      const prefix = account && account !== p.task_name ? account + " · " : "";
      notify(who + prefix + (p.message || runSummary(p)));
      // 签到可能暂停了任务、或把授权标成失效：界面上的配置要跟上。
      // 用户敲到一半的输入不能被这次重读抹掉（见 mergeRemote）。
      if (p.checkin) void refreshConfig();
      // 「执行全部」是一个接一个跑的：这次结束不代表都结束了，跑没跑完看后端的登记
      refreshStatus();
      refreshLogs();
    });
    const offBind = listen("site-bind-complete", (event) => {
      void onBindComplete(event.payload as BindComplete);
    });
    const offHandoff = listen("cloud-handoff", () => {
      void refreshConfig();
      void refreshStatus();
      cloudReload();
    });
    // 开机后云端结果会一起到，只刷新列表，避免重复弹提示。
    const offCloudRuns = listen("cloud-runs", () => {
      void refreshLogs();
      void refreshStatus();
    });
    // 后台自动核对把一条「待核实 / 待确认」查成了已签到：任务卡与提醒要跟着收起来
    const offRechecked = listen("checkin-rechecked", () => {
      void refreshStatus();
      void refreshLogs();
    });
    // 云端不再认这台电脑（设备在网页上被吊销）：后端已经把任务改回本机执行并断开。
    // 这不是用户在界面上做的操作，不说一声，任务就无声无息地换了地方跑。
    const offCloudRevoked = listen("cloud-revoked", (event) => {
      const p = event.payload as { notice: string };
      notify(p.notice);
      void refreshConfig();
      void refreshStatus();
      void refreshLogs();
      cloudReload();
    });
    return () => {
      offStart.then((f) => f());
      offDone.then((f) => f());
      offBind.then((f) => f());
      offHandoff.then((f) => f());
      offCloudRuns.then((f) => f());
      offRechecked.then((f) => f());
      offCloudRevoked.then((f) => f());
    };
  }, [loadAll, notify, refreshStatus, refreshLogs, refreshConfig, onBindComplete, setTemplates, cloudReload]);
}
