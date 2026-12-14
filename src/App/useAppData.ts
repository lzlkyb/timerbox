import { useCallback, useEffect, useRef, useState } from "react";
import { api, type AppConfig, type LastRun, type RunRecord, type SiteTemplate, type Status } from "../api";
import { mergeRemote, type PendingEdits } from "../remoteMerge";
import { DEFAULT_CFG } from "./meta";

export interface AppData {
  cfg: AppConfig;
  setCfg: React.Dispatch<React.SetStateAction<AppConfig>>;
  logs: RunRecord[];
  status: Status | null;
  last: LastRun | null;
  templates: SiteTemplate[];
  setTemplates: (list: SiteTemplate[]) => void;
  /** 刚点了「执行」、后端还没登记上「正在执行」的那一小段时间 */
  pendingRun: boolean;
  setPendingRun: (value: boolean) => void;
  running: boolean;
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
export function useAppData(notify: (msg: string) => void): AppData {
  const [cfg, setCfg] = useState<AppConfig>(DEFAULT_CFG);
  const [logs, setLogs] = useState<RunRecord[]>([]);
  const [status, setStatus] = useState<Status | null>(null);
  const [last, setLast] = useState<LastRun | null>(null);
  const [pendingRun, setPendingRun] = useState(false);
  const [templates, setTemplates] = useState<SiteTemplate[]>([]);
  const unsaved = useRef<PendingEdits>(new Set());

  // 「正在执行」以后端的登记为准：主窗口在任务跑到一半时重建，开始事件早就发过了，
  // 靠配对开始/结束事件会一直显示「没在跑」。
  const running = pendingRun || status?.running != null;

  // 后端 `get_status` 是 async 的（磁盘 IO 与锁都在阻塞线程池里等），两次请求
  // 可以同时在飞：30 秒的轮询撞上 `run-complete` 的立即刷新时，先发的那次可能
  // 后回来，把「正在执行」这类状态覆盖成旧的。只认最后一次请求的结果。
  const statusSeq = useRef(0);
  const refreshStatus = useCallback(async () => {
    const seq = ++statusSeq.current;
    try {
      const s = await api.getStatus();
      if (seq !== statusSeq.current) return;
      setStatus(s);
      setLast(s.last);
      // 没有任务在跑，点「执行」时立的那块占位才可以撤
      if (!s.running) setPendingRun(false);
    } catch (e) {
      if (seq !== statusSeq.current) return;
      notify(`读取状态失败: ${e}`);
    }
  }, [notify]);

  const refreshLogs = useCallback(async () => {
    try {
      setLogs(await api.getLogs());
    } catch {
      /* 首次无日志文件 */
    }
  }, []);

  /** 最新的配置。回调里读它，不读闭包里那份可能已经旧了的 state */
  const cfgRef = useRef(cfg);
  cfgRef.current = cfg;

  /** 后端的配置回到界面。有没提交的输入时只更新其余部分，不整份替换。 */
  const refreshConfig = useCallback(async (): Promise<AppConfig | null> => {
    try {
      const remote = await api.getConfig();
      const next = mergeRemote(cfgRef.current, remote, unsaved.current);
      setCfg(next);
      return next;
    } catch (e) {
      notify(`读取配置失败: ${e}`);
      return null;
    }
  }, [notify]);

  const loadAll = useCallback(async () => {
    await refreshConfig();
    await refreshStatus();
    await refreshLogs();
  }, [refreshConfig, refreshStatus, refreshLogs]);

  // 30 秒一次的轮询只刷后端状态。时间显示由需要按分钟走时的组件自己维护
  // （见 useNow / useLocalDay）：原先在这里 setNow(new Date()) 会让整棵应用树
  // 每 30 秒重渲一遍，日志、任务卡这些跟时间无关的部分也一起陪跑。
  useEffect(() => {
    const id = window.setInterval(() => {
      refreshStatus();
    }, 30_000);
    return () => window.clearInterval(id);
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
    unsaved,
    refreshConfig,
    refreshStatus,
    refreshLogs,
    loadAll,
  };
}
