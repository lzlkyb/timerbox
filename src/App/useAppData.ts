import { useCallback, useEffect, useRef, useState } from "react";
import { whileVisible } from "../panelActivity";
import { api, type AppConfig, type LastRun, type RunRecord, type SiteTemplate, type Status } from "../api";
import { mergeRemote, type PendingEdits } from "../remoteMerge";
import { DEFAULT_CFG } from "./meta";
import type { Notify } from "./useToast";

export interface AppData {
  cfg: AppConfig;
  setCfg: React.Dispatch<React.SetStateAction<AppConfig>>;
  logs: RunRecord[];
  status: Status | null;
  last: LastRun | null;
  templates: SiteTemplate[];
  setTemplates: (list: SiteTemplate[]) => void;
  /** 刚点了「执行」/「全部执行」、后端还没登记上「正在执行」的那一小段时间；值是任务 id，「全部」记为 "*" */
  pendingRun: string | null;
  setPendingRun: React.Dispatch<React.SetStateAction<string | null>>;
  running: boolean;
  /** 此刻正在执行的任务 id；「全部执行」占位期间为 null */
  runningTaskId: string | null;
  /** 首次读取配置/状态已经完成：完成前界面显示加载占位，不闪空态与 0 计数 */
  ready: boolean;
  /** 还没提交的输入。后台重新读配置时要把它们留住 */
  unsaved: React.RefObject<PendingEdits>;
  refreshConfig: () => Promise<AppConfig | null>;
  refreshStatus: () => Promise<void>;
  refreshLogs: () => Promise<void>;
  loadAll: () => Promise<void>;
}

/**
 * 界面上的那几份后端数据：配置、运行状态、执行日志、站点模板。
 * 刷新时以「后端为准、未提交的输入保留」为原则（见 mergeRemote）。
 */
export function useAppData(notify: Notify): AppData {
  const [cfg, setCfg] = useState<AppConfig>(DEFAULT_CFG);
  const [logs, setLogs] = useState<RunRecord[]>([]);
  const [status, setStatus] = useState<Status | null>(null);
  const [last, setLast] = useState<LastRun | null>(null);
  const [pendingRun, setPendingRunState] = useState<string | null>(null);
  // setPendingRun 的同步镜像：轮询回来「没在跑」时先看这里，已经是 null 就不去
  // 调 setState（同一值调用 setState 仍会让组件多走一遍渲染）。
  const pendingRunRef = useRef<string | null>(null);
  pendingRunRef.current = pendingRun;
  const setPendingRun = useCallback<React.Dispatch<React.SetStateAction<string | null>>>(
    (next) => {
      const value = typeof next === "function" ? next(pendingRunRef.current) : next;
      if (value === pendingRunRef.current) return;
      pendingRunRef.current = value;
      setPendingRunState(value);
    },
    [],
  );
  const [ready, setReady] = useState(false);
  const [templates, setTemplates] = useState<SiteTemplate[]>([]);
  const unsaved = useRef<PendingEdits>(new Set());

  // 「正在执行」以后端的登记为准：主窗口在任务跑到一半时重建，开始事件早就发过了，
  // 靠配对开始/结束事件会一直显示「没在跑」。
  const running = pendingRun !== null || status?.running != null;
  // 点下「执行」到后端登记之间，用占位里的任务 id 指定是哪张卡在转
  const runningTaskId =
    status?.running?.task_id ?? (pendingRun && pendingRun !== "*" ? pendingRun : null);

  // 后端 `get_status` 是 async 的（磁盘 IO 与锁都在阻塞线程池里等），两次请求
  // 可以同时在飞：30 秒的轮询撞上 `run-complete` 的立即刷新时，先发的那次可能
  // 后回来，把「正在执行」这类状态覆盖成旧的。只认最后一次请求的结果。
  // 轮询回来的内容没变就不 setState：`get_status` 每 30 秒给的是新对象，
  // 照单收下会让整棵应用树重渲一遍，而 next_run、last 这些大半时候是一样的。
  const statusSeq = useRef(0);
  const seenStatus = useRef<string | null>(null);
  const seenLast = useRef<string | null>(null);
  const refreshStatus = useCallback(async () => {
    const seq = ++statusSeq.current;
    try {
      const s = await api.getStatus();
      if (seq !== statusSeq.current) return;
      const statusJson = JSON.stringify(s);
      if (statusJson !== seenStatus.current) {
        seenStatus.current = statusJson;
        setStatus(s);
      }
      const lastJson = JSON.stringify(s.last ?? null);
      if (lastJson !== seenLast.current) {
        seenLast.current = lastJson;
        setLast(s.last);
      }
      // 没有任务在跑，点「执行」时立的那块占位才可以撤
      if (!s.running && pendingRunRef.current !== null) setPendingRun(null);
    } catch (e) {
      if (seq !== statusSeq.current) return;
      notify(`读取状态失败: ${e}`, "error");
    }
  }, [notify, setPendingRun]);

  const logsSeq = useRef(0);
  const seenLogs = useRef<string | null>(null);
  const refreshLogs = useCallback(async () => {
    const seq = ++logsSeq.current;
    try {
      const next = await api.getLogs();
      if (seq !== logsSeq.current) return;
      const logsJson = JSON.stringify(next);
      if (logsJson === seenLogs.current) return;
      seenLogs.current = logsJson;
      setLogs(next);
    } catch {
      /* 首次无日志文件 */
    }
  }, []);

  /** 最新的配置。回调里读它，不读闭包里那份可能已经旧了的 state */
  const cfgRef = useRef(cfg);
  cfgRef.current = cfg;

  /** 后端的配置回到界面。有没提交的输入时只更新其余部分，不整份替换。 */
  const configSeq = useRef(0);
  const refreshConfig = useCallback(async (): Promise<AppConfig | null> => {
    const seq = ++configSeq.current;
    try {
      const remote = await api.getConfig();
      if (seq !== configSeq.current) return null;
      const next = mergeRemote(cfgRef.current, remote, unsaved.current);
      cfgRef.current = next;
      setCfg(next);
      return next;
    } catch (e) {
      if (seq !== configSeq.current) return null;
      notify(`读取配置失败: ${e}`, "error");
      return null;
    }
  }, [notify]);

  const loadAll = useCallback(async () => {
    try {
      // 三个 IPC 互不依赖，各自在后端阻塞线程池里读盘，一起发比排队等快
      await Promise.all([refreshConfig(), refreshStatus(), refreshLogs()]);
    } finally {
      setReady(true);
    }
  }, [refreshConfig, refreshStatus, refreshLogs]);

  // 30 秒一次的轮询只刷后端状态。时间显示由需要按分钟走时的组件自己维护
  // （见 useNow / useLocalDay）：原先在这里 setNow(new Date()) 会让整棵应用树
  // 每 30 秒重渲一遍，日志、任务卡这些跟时间无关的部分也一起陪跑。
  // 窗口收起/最小化时不发请求（反正看不到），重新显示时立刻补一次。
  useEffect(() => {
    return whileVisible(refreshStatus, 30_000);
  }, [refreshStatus]);

  return {
    cfg,
    setCfg,
    logs,
    status,
    last,
    templates,
    setTemplates,
    pendingRun,
    setPendingRun,
    running,
    runningTaskId,
    ready,
    unsaved,
    refreshConfig,
    refreshStatus,
    refreshLogs,
    loadAll,
  };
}
