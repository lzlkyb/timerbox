import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type UpdateState } from "./api";

/** 从执行态回到 idle，用于错误提示关闭后复位。 */
const IDLE: UpdateState = {
  phase: "idle",
  info: null,
  downloaded: 0,
  total: 0,
  error: null,
  errorKind: null,
};

export interface UpdateController {
  state: UpdateState;
  /** 有进行中的操作（检查/下载/安装），按钮应禁用 */
  busy: boolean;
  /** 忙碌提示文字 */
  busyLabel: string;
  /** 「忙碌但有任务在跑」→ 后端返回 BUSY:xxx */
  busyTask: string | null;
  check: () => void;
  download: () => void;
  install: (force?: boolean) => void;
  dismiss: () => void;
}

/**
 * 更新状态机。
 *
 * 事实来源是后端 `get_update_state`（窗口重建后也能拿回真相），事件只是**通知**。
 * 所以挂载时先查一次状态，再订阅事件——顺序反了就会漏掉「挂载前已进入 staged」。
 */
export function useUpdate(onNotify: (msg: string) => void): UpdateController {
  const [state, setState] = useState<UpdateState>(IDLE);
  const [busyTask, setBusyTask] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;

    // 先拉状态：窗口可能是在「已下载完成」之后才打开的
    api
      .getUpdateState()
      .then((s) => {
        if (alive) setState(s);
      })
      .catch(() => {
        /* 后端未就绪，保持 idle */
      });

    // 再订阅。两个监听分开命名，避免 unlisten 互相覆盖
    const unlisteners: Array<() => void> = [];

    listen<UpdateState>("update:state", (e) => {
      if (alive) setState(e.payload);
    }).then((un) => {
      if (alive) unlisteners.push(un);
      else un();
    });

    // 进度事件比状态事件高频（100ms 一次），单独处理以免覆盖 phase
    listen<{ downloaded: number; total: number }>("update:progress", (e) => {
      if (!alive) return;
      setState((prev) =>
        prev.phase === "downloading"
          ? { ...prev, downloaded: e.payload.downloaded, total: e.payload.total }
          : prev
      );
    }).then((un) => {
      if (alive) unlisteners.push(un);
      else un();
    });

    // 启动后延迟检查一次：不阻塞界面首帧，也不和「读配置」抢网络
    const timer = window.setTimeout(() => {
      api.checkUpdate().catch((e) => {
        // 不打扰用户，但必须留下证据：否则「自动检查没反应」无从排查
        api.logFrontendError("启动检查更新失败", String(e)).catch(() => {});
      });
    }, 3000);

    return () => {
      alive = false;
      window.clearTimeout(timer);
      for (const un of unlisteners) un();
    };
  }, []);

  const check = useCallback(() => {
    api.checkUpdate().catch((e) => onNotify(`检查更新失败: ${e}`));
  }, [onNotify]);

  const download = useCallback(() => {
    api.downloadUpdate().catch((e) => onNotify(`下载失败: ${e}`));
  }, [onNotify]);

  const install = useCallback(
    (force = false) => {
      setBusyTask(null);
      api.installUpdate(force).catch((e: unknown) => {
        const msg = String(e);
        // 后端用 BUSY:任务名 表示「正在执行任务」，前端据此给「仍要更新」
        if (msg.includes("BUSY:")) {
          setBusyTask(msg.split("BUSY:")[1] ?? "任务");
          return;
        }
        onNotify(`安装失败: ${msg}`);
      });
    },
    [onNotify]
  );

  const dismiss = useCallback(() => {
    setBusyTask(null);
    setState((prev) => (prev.phase === "error" ? IDLE : prev));
  }, []);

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

  return { state, busy, busyLabel, busyTask, check, download, install, dismiss };
}