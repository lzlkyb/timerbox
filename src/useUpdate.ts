import type { Notify } from "./App/useToast";
import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, parseBusy, type Busy, type ForceUpdatePolicy, type UpdateState } from "./api";
import { useUpdatePolling } from "./useUpdatePolling";

/** 从执行态回到 idle，用于错误提示关闭后复位。 */
const IDLE: UpdateState = {
  phase: "idle",
  info: null,
  downloaded: 0,
  total: 0,
  cached: false,
  error: null,
  errorKind: null,
};

const LAST_CHECK_KEY = "timerbox_last_update_check";
// 老版本的“稍后”也会写入旧键，不能把它升级为用户永久忽略的决定。
const DISMISSED_KEY = "timerbox_ignored_update_version";
const PRELOAD_KEY = "timerbox_auto_preload_update";
export const PENDING_VERSION_KEY = "timerbox_pending_update_version";

function remember(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch { /* 存储不可用时保留本次会话的行为 */ }
}

function readLastCheck(): number | null {
  try {
    const time = Number(localStorage.getItem(LAST_CHECK_KEY));
    return Number.isFinite(time) && time > 0 && time <= Date.now() ? time : null;
  } catch {
    return null;
  }
}

function readDismissed(): string | null {
  try {
    return localStorage.getItem(DISMISSED_KEY);
  } catch {
    return null;
  }
}

export interface UpdateController {
  state: UpdateState;
  /** 有进行中的操作（检查/下载/安装），按钮应禁用 */
  busy: boolean;
  /** 忙碌提示文字 */
  busyLabel: string;
  /** 「忙碌但有任务在跑」→ 后端返回 `BUSY:分类:名称` */
  busyTask: Busy | null;
  /** 当前下载速度（字节/秒），仅 downloading 阶段有效 */
  speed: number;
  /** 已切换到第几个源（从 1 开始）；1 表示没切过 */
  sourceIndex: number;
  /** 强制更新策略；非空即需要显示不可关闭遮罩 */
  policy: ForceUpdatePolicy | null;
  /** 上次完成检查的时间（毫秒时间戳） */
  lastCheckedAt: number | null;
  /** 是否已明确忽略当前版本 */
  isDismissed: (version?: string) => boolean;
  /** 打开请求的递增信号：设置页的状态胶囊点一下就回到弹框 */
  openSignal: number;
  /** 请求打开更新弹框。递增而不是布尔：连点两次也要能响应 */
  openPanel: () => void;
  check: () => void;
  download: () => void;
  install: (confirmed?: string) => void;
  autoPreload: boolean;
  setAutoPreload: (enabled: boolean) => void;
  ignore: () => void;
  prompted: string | null;
  markPrompted: (version: string) => void;
  cancel: () => void;
  dismiss: () => void;
  refreshPolicy: () => void;
  quitApp: () => void;
}

/**
 * 更新状态机。
 *
 * 事实来源是后端 `get_update_state`（窗口重建后也能拿回真相），事件只是**通知**。
 * 挂载时先订阅再取快照；快照请求期间若收到事件，不能用过时快照覆盖新状态。
 */
export function useUpdate(onNotify: Notify): UpdateController {
  const [state, setState] = useState<UpdateState>(IDLE);
  const [busyTask, setBusyTask] = useState<Busy | null>(null);
  const [speed, setSpeed] = useState(0);
  const [sourceIndex, setSourceIndex] = useState(1);
  const [verdict, setVerdict] = useState<ForceUpdatePolicy | null>(null);
  const policy = verdict?.min && verdict.mandatory !== false ? verdict : null;
  const [prefsReady, setPrefsReady] = useState(false);
  const [autoPreload, setPreload] = useState(() => {
    try { return localStorage.getItem(PRELOAD_KEY) !== "false"; } catch { return true; }
  });
  const attempted = useRef<string | null>(null);
  const [paused, setPaused] = useState<string | null>(null);
  const [prompted, markPrompted] = useState<string | null>(null);
  const installing = useRef(false);
  const [lastCheckedAt, setLastCheckedAt] = useState<number | null>(readLastCheck);
  const [dismissedVersion, setDismissedVersion] = useState<string | null>(readDismissed);
  const [openSignal, setOpenSignal] = useState(0);

  const stateRef = useRef(state);
  stateRef.current = state;
  const lastCheckedRef = useRef(lastCheckedAt);
  lastCheckedRef.current = lastCheckedAt;
  const dismissedRef = useRef(dismissedVersion);
  dismissedRef.current = dismissedVersion;

  const markChecked = useCallback(() => {
    const now = Date.now();
    lastCheckedRef.current = now;
    setLastCheckedAt(now);
    try {
      localStorage.setItem(LAST_CHECK_KEY, String(now));
    } catch {
      /* localStorage 不可用时只影响展示 */
    }
  }, []);

  const policyPending = useRef(false);
  const refreshPolicy = useCallback(() => {
    if (policyPending.current) return;
    policyPending.current = true;
    api
      .getUpdatePolicy()
      .then(setVerdict)
      .catch(() => { /* IPC 失败不是已撤销，保留上次有效判定 */ })
      .finally(() => { policyPending.current = false; });
  }, []);

  useUpdatePolling(refreshPolicy, lastCheckedRef, stateRef, verdict);

  useEffect(() => {
    if (prefsReady) void api.updatePreferences(autoPreload, dismissedVersion, paused, prompted).catch(() => {});
  }, [prefsReady, autoPreload, dismissedVersion, paused, prompted]);

  useEffect(() => {
    let alive = true;

    let revision = 0;
    let checking = false;
    const unlisteners: Array<() => void> = [];
    const retries = new Set<number>();

    // 重试订阅时不能反复恢复偏好，否则会覆盖用户刚做的暂停和稍后选择。
    void api.updatePreferences(autoPreload, dismissedRef.current, null, null, true).catch(() => null).then(prefs => {
      if (!alive) return;
      if (prefs) {
        setPaused(prefs[0]);
        markPrompted(prefs[1]);
      }
      setPrefsReady(true);
    });

    function accept(next: UpdateState) {
      if (next.phase === "error") remember(PENDING_VERSION_KEY, null);
      // 命中缓存时会先经过 verifying。仅远端确认过的结果刷新检查时间。
      if (next.phase === "checking") checking = true;
      else if (next.phase !== "verifying") {
        if (checking && !next.offline && ["idle", "available", "staged"].includes(next.phase)) markChecked();
        checking = false;
      }
      stateRef.current = next;
      setState(next);
      // 阶段离开下载态就把速度归零，否则弹窗会一直显示上次的速度
      if (next.phase !== "downloading") {
        setSpeed(0);
        setSourceIndex(1);
      }
    }

    function snapshot() {
      const at = ++revision;
      void api.getUpdateState().then(next => {
        if (alive && at === revision) accept(next);
      }).catch(() => {});
    }

    // 每个通道单独重试，避免重复注册正常通道。状态订阅恢复后再读一次，补齐漏掉的事件。
    function subscribe<T>(name: string, handler: (event: { payload: T }) => void, delay = 1000) {
      void listen<T>(name, handler).then(un => {
        if (!alive) { un(); return; }
        unlisteners.push(un);
        if (name === "update:state") snapshot();
      }, error => {
        if (!alive) return;
        if (delay === 1000) void api.logFrontendError(name + " 订阅失败", String(error)).catch(() => {});
        if (name === "update:state" || name === "update:progress") snapshot();
        const timer = window.setTimeout(() => {
          retries.delete(timer);
          subscribe(name, handler, Math.min(delay * 2, 5000));
        }, delay);
        retries.add(timer);
      });
    }

    subscribe<UpdateState>("update:state", ({ payload }) => {
      if (!alive) return;
      revision++;
      accept(payload);
    });

    // 进度事件比状态事件高频（250ms 一次），单独处理以免覆盖 phase
    subscribe<{ downloaded: number; total: number; bytesPerSec?: number }>(
      "update:progress",
      (e) => {
        if (!alive) return;
        setState((prev) =>
          prev.phase === "downloading"
            ? { ...prev, downloaded: e.payload.downloaded, total: e.payload.total }
            : prev
        );
        setSpeed(e.payload.bytesPerSec ?? 0);
      }
    );

    // 切源：主连接太慢，后端换了一条路接着下。告诉用户一声，
    // 否则进度条会莫名回退（新源的已下字节可能更少）。
    subscribe<number>("update:switch-source", (e) => {
      if (alive) setSourceIndex(e.payload);
    });

    return () => {
      alive = false;
      for (const timer of retries) window.clearTimeout(timer);
      for (const un of unlisteners) un();
    };
  }, [markChecked]);

  const openPanel = useCallback(() => setOpenSignal((n) => n + 1), []);
  const check = useCallback(() => {
    openPanel();
    refreshPolicy();
    api.checkUpdate(true).catch(() => onNotify("检查更新失败，请查看错误详情", "error"));
  }, [onNotify, openPanel, refreshPolicy]);

  const startDownload = useCallback((automatic: boolean) => {
    const version = stateRef.current.info?.version;
    if (!automatic) setPaused(null);
    attempted.current = version ?? null;
    api.downloadUpdate(version, automatic).catch(() => {
      if (!automatic) onNotify("下载失败，请查看更新详情", "error");
    });
  }, [onNotify]);
  const download = useCallback(() => startDownload(false), [startDownload]);
  const cancel = useCallback(() => {
    setPaused(stateRef.current.info?.version ?? null);
    api.cancelDownload().catch(() => onNotify("取消下载失败，请重试", "error"));
  }, [onNotify]);
  const setAutoPreload = useCallback((enabled: boolean) => {
    setPreload(enabled);
    remember(PRELOAD_KEY, String(enabled));
    if (enabled) {
      attempted.current = null;
      setPaused(null);
    }
  }, []);

  useEffect(() => {
    const version = state.info?.version;
    if (!prefsReady || !autoPreload || state.phase !== "available" || !version ||
        paused === version || attempted.current === version ||
        (!policy && dismissedVersion === version)) return;
    startDownload(true);
  }, [prefsReady, autoPreload, state, dismissedVersion, policy, startDownload, paused]);

  const install = useCallback((confirmed?: string) => {
    const { info, phase } = stateRef.current;
    if (installing.current || !info) return;
    if (phase !== "ready" && !info.packageId) { check(); return; }
    installing.current = true;
    setBusyTask(null);
    // Windows 安装器接管后进程可能直接退出，须先记下目标供下次启动核对。
    remember(PENDING_VERSION_KEY, info.version);
    const action = phase === "ready" ? api.restartUpdate(confirmed ?? null)
      : api.installUpdate(info.version, info.packageId!, confirmed ?? null);
    action.catch((e: unknown) => {
      if (phase !== "ready") remember(PENDING_VERSION_KEY, null);
      const busy = parseBusy(e);
      if (busy) setBusyTask(busy);
      else onNotify(String(e), "error");
    }).finally(() => { installing.current = false; });
  }, [check, onNotify]);

  const dismiss = useCallback(() => setBusyTask(null), []);
  const ignore = useCallback(() => {
    const version = stateRef.current.info?.version;
    if (!version || policy) return;
    dismissedRef.current = version;
    setDismissedVersion(version);
    remember(DISMISSED_KEY, version);
  }, [policy]);

  const isDismissed = useCallback(
    (version?: string) => Boolean(version && version === dismissedRef.current),
    []
  );

  const quitApp = useCallback(() => {
    api.quitApp().catch((e) => onNotify(`退出失败: ${e}`));
  }, [onNotify]);

  const busy =
    state.phase === "checking" ||
    state.phase === "downloading" ||
    state.phase === "verifying" ||
    (state.phase === "ready" && !state.error) ||
    state.phase === "installing";

  const busyLabel = state.phase === "verifying" ? "正在校验…" : state.phase === "ready" ? "正在重启…" :
    state.phase === "checking"
      ? "正在检查…"
      : state.phase === "downloading"
        ? "正在下载…"
        : state.phase === "installing"
          ? "正在安装…"
          : "";

  return {
    state,
    busy,
    busyLabel,
    busyTask,
    speed,
    sourceIndex,
    policy,
    lastCheckedAt,
    autoPreload,
    setAutoPreload,
    ignore,
    prompted,
    markPrompted,
    isDismissed,
    openSignal,
    openPanel,
    check,
    download,
    install,
    cancel,
    dismiss,
    refreshPolicy,
    quitApp,
  };
}
