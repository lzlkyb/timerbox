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
const DISMISSED_KEY = "timerbox_dismissed_update_version";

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
  /** 是否已点过「稍后」抑制当前版本 */
  isDismissed: (version?: string) => boolean;
  /** 打开请求的递增信号：设置页的状态胶囊点一下就回到弹框 */
  openSignal: number;
  /** 请求打开更新弹框。递增而不是布尔：连点两次也要能响应 */
  openPanel: () => void;
  check: () => void;
  download: () => void;
  install: (force?: boolean) => void;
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
  const [policy, setPolicy] = useState<ForceUpdatePolicy | null>(null);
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
      .then(setPolicy)
      .catch(() => setPolicy(null))
      .finally(() => { policyPending.current = false; });
  }, []);

  useUpdatePolling(refreshPolicy, lastCheckedRef);

  useEffect(() => {
    let alive = true;

    let revision = 0;
    const unlisteners: Array<() => void> = [];

    listen<UpdateState>("update:state", (e) => {
      if (!alive) return;
      revision += 1;
      if (stateRef.current.phase === "checking" && ["idle", "available", "staged"].includes(e.payload.phase)) markChecked();
      stateRef.current = e.payload;
      setState(e.payload);
      // 阶段离开下载态就把速度归零，否则弹窗会一直显示上次的速度
      if (e.payload.phase !== "downloading") {
        setSpeed(0);
        setSourceIndex(1);
      }
    }).then(async (un) => {
      if (!alive) { un(); return; }
      unlisteners.push(un);
      const at = revision;
      try {
        const snapshot = await api.getUpdateState();
        if (alive && at === revision) {
          stateRef.current = snapshot;
          setState(snapshot);
        }
      } catch { /* 后端未就绪，等待后续事件或手动检查 */ }
    }).catch((e) => { void api.logFrontendError("更新状态订阅失败", String(e)).catch(() => {}); });

    // 进度事件比状态事件高频（250ms 一次），单独处理以免覆盖 phase
    listen<{ downloaded: number; total: number; bytesPerSec?: number }>(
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
    ).then((un) => {
      if (alive) unlisteners.push(un);
      else un();
    });

    // 切源：主连接太慢，后端换了一条路接着下。告诉用户一声，
    // 否则进度条会莫名回退（新源的已下字节可能更少）。
    listen<number>("update:switch-source", (e) => {
      if (alive) setSourceIndex(e.payload);
    }).then((un) => {
      if (alive) unlisteners.push(un);
      else un();
    });

    return () => {
      alive = false;
      for (const un of unlisteners) un();
    };
  }, [markChecked]);

  const reportCheckError = useCallback(
    (e: unknown, prefix: string) => {
      // 自动检查失败只写日志；用户主动点才用 toast，避免开机弹红条。
      api.logFrontendError(prefix, String(e)).catch(() => {});
    },
    []
  );

  const check = useCallback(() => {
    api.checkUpdate().catch((e) => {
      reportCheckError(e, "手动检查更新失败");
      onNotify(`检查更新失败: ${e}`, "error");
    });
  }, [onNotify, reportCheckError]);

  const download = useCallback(() => {
    api.downloadUpdate().catch((e) => onNotify(`下载失败: ${e}`));
  }, [onNotify]);

  const install = useCallback(
    (force = false) => {
      setBusyTask(null);
      api.installUpdate(force).catch((e: unknown) => {
        // 后端用 `BUSY:分类:任务名` 表示「有事情正在进行」，前端据此给出
        // 对得上的后果说明和「仍要更新」
        const busy = parseBusy(e);
        if (busy) {
          setBusyTask(busy);
          return;
        }
        onNotify(`安装失败: ${e}`, "error");
      });
    },
    [onNotify]
  );

  const cancel = useCallback(() => {
    api.cancelDownload().catch((e) => onNotify(`取消失败: ${e}`));
  }, [onNotify]);

  const dismiss = useCallback(() => {
    setBusyTask(null);
    // 错误态的「关闭」只复位提示；有版本可忽略时才按版本记忆。
    if (stateRef.current.phase === "error") {
      setState((prev) => (prev.phase === "error" ? IDLE : prev));
      return;
    }
    const version = stateRef.current.info?.version;
    if (!version) return;
    dismissedRef.current = version;
    setDismissedVersion(version);
    try {
      localStorage.setItem(DISMISSED_KEY, version);
    } catch {
      /* localStorage 不可用时只影响本次会话 */
    }
  }, []);

  const isDismissed = useCallback(
    (version?: string) => Boolean(version && version === dismissedRef.current),
    []
  );

  const openPanel = useCallback(() => setOpenSignal((n) => n + 1), []);

  const quitApp = useCallback(() => {
    api.quitApp().catch((e) => onNotify(`退出失败: ${e}`));
  }, [onNotify]);

  const busy =
    state.phase === "checking" ||
    state.phase === "downloading" ||
    state.phase === "installing";

  const busyLabel =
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
