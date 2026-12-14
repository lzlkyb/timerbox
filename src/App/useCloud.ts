import { useCallback, useEffect, useRef, useState } from "react";
import { api, type AppCloudDashboard, type CloudState } from "../api";

export interface CloudCtl {
  cloud: CloudState | null;
  dashboard: AppCloudDashboard | null;
  origin: string;
  setOrigin: (value: string) => void;
  code: string;
  setCode: (value: string) => void;
  busy: boolean;
  msg: CloudFeedback | null;
  /** 时间戳 → 本地时间；0 表示从未同步过 */
  time: (ts: number) => string;
  saveOrigin: (raw: string) => Promise<void>;
  test: () => Promise<void>;
  pair: () => Promise<void>;
  unpair: () => Promise<void>;
  sync: () => Promise<void>;
  /**
   * 重新上传「由云端执行」的凭据。上次没传上去（断网、站点会话过期、密码填错）
   * 之后用它补救，不必把任务关掉再开一次。
   */
  retryCreds: () => Promise<void>;
  login: (email: string, password: string) => Promise<CloudState>;
  connectDevice: () => Promise<CloudState>;
  logout: () => Promise<void>;
  /** 后端状态变了（比如被吊销）：重读一遍 */
  reload: () => void;
  refreshDashboard: () => Promise<AppCloudDashboard | null>;
}

export interface CloudFeedback {
  kind: "success" | "error";
  text: string;
}

/**
 * 云端控制面。地址默认由后端给（编译期常量），这里只保留用户输入；
 * 每次操作失败的原因都落在 `msg` 或状态里，面板看得见。
 */
export function useCloud(): CloudCtl {
  const [cloud, setCloud] = useState<CloudState | null>(null);
  const [dashboard, setDashboard] = useState<AppCloudDashboard | null>(null);
  const [origin, setOrigin] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<CloudFeedback | null>(null);
  const originSave = useRef<Promise<void> | null>(null);
  const feedbackVersion = useRef(0);

  function nextFeedbackVersion(): number {
    feedbackVersion.current += 1;
    return feedbackVersion.current;
  }

  function publishFeedback(version: number, feedback: CloudFeedback) {
    if (version === feedbackVersion.current) setMsg(feedback);
  }

  function editOrigin(value: string) {
    feedbackVersion.current += 1;
    setOrigin(value);
  }

  const reload = useCallback(() => {
    api.getCloudState().then(setCloud).catch(() => {});
  }, []);

  const refreshDashboard = useCallback(async () => {
    if (!cloud?.logged_in) {
      setDashboard(null);
      return null;
    }
    const next = await api.getAppCloudDashboard();
    setDashboard(next);
    return next;
  }, [cloud?.logged_in]);

  useEffect(() => {
    api
      .getCloudState()
      .then((s) => {
        setCloud(s);
        setOrigin(s.origin);
      })
      .catch((e) => setMsg({ kind: "error", text: `读取云端状态失败: ${e}` }));
  }, []);

  useEffect(() => {
    if (cloud?.logged_in) void refreshDashboard().catch(() => {});
    else setDashboard(null);
  }, [cloud?.logged_in, refreshDashboard]);

  function time(ts: number): string {
    return ts > 0 ? new Date(ts * 1000).toLocaleString() : "从未";
  }

  async function saveOrigin(raw: string) {
    const version = nextFeedbackVersion();
    const previousSave = originSave.current;
    const pending = (async () => {
      if (previousSave) await previousSave;
      try {
        const s = await api.setCloudOrigin(raw);
        if (version !== feedbackVersion.current) return;
        setCloud(s);
        setOrigin(s.origin);
        publishFeedback(version, {
          kind: "success",
          text: raw.trim() === "" ? "已恢复默认服务器" : "服务器地址已保存",
        });
      } catch (e) {
        publishFeedback(version, { kind: "error", text: String(e) });
      }
    })();
    originSave.current = pending;
    try {
      await pending;
    } finally {
      if (originSave.current === pending) originSave.current = null;
    }
  }

  async function test() {
    const version = nextFeedbackVersion();
    const pendingSave = originSave.current;
    setBusy(true);
    setMsg(null);
    try {
      if (pendingSave) await pendingSave;
      if (version !== feedbackVersion.current) return;
      const meta = await api.testCloud(origin);
      publishFeedback(version, { kind: "success", text: `连接成功：${meta.service} ${meta.version}` });
    } catch (e) {
      publishFeedback(version, { kind: "error", text: String(e) });
    } finally {
      setBusy(false);
    }
  }

  async function pair() {
    const version = nextFeedbackVersion();
    const pendingSave = originSave.current;
    setBusy(true);
    setMsg(null);
    try {
      if (pendingSave) await pendingSave;
      if (version !== feedbackVersion.current) return;
      const s = await api.pairDevice(origin, code.trim(), "");
      setCloud(s);
      setCode("");
      setMsg({ kind: "success", text: "已连接云端" });
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      // 失败原因也要落到面板的 last_error 上，别只停在一条消息里
      reload();
    } finally {
      setBusy(false);
    }
  }

  async function unpair() {
    setBusy(true);
    try {
      const s = await api.unpairDevice();
      setCloud(s);
      setMsg({ kind: "success", text: "已断开云端连接" });
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      // 断开本身已经完成、只是收尾没做干净（服务器上的凭据没删掉）时，后端也走错误通道。
      // 所以这里要重读状态：面板不能还显示着「已连接」
      reload();
    } finally {
      setBusy(false);
    }
  }

  async function sync() {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.syncNow();
      setCloud(s);
      setMsg({ kind: "success", text: "同步完成" });
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      reload();
    } finally {
      setBusy(false);
    }
  }

  async function retryCreds() {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.retryCloudCredentials();
      setCloud(s);
      setMsg({ kind: "success", text: "云端登录信息已更新" });
    } catch (e) {
      // 部分成功也算失败：没传上去的那几份原因在后端的 cred_error 上，重读一遍就显示出来
      setMsg({ kind: "error", text: String(e) });
      reload();
    } finally {
      setBusy(false);
    }
  }

  async function login(email: string, password: string): Promise<CloudState> {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.cloudLogin(email, password);
      setCloud(s);
      setMsg({ kind: "success", text: s.paired ? "已登录并连接这台设备" : "已登录云端账号" });
      return s;
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      throw e;
    } finally {
      setBusy(false);
    }
  }

  async function connectDevice(): Promise<CloudState> {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.cloudConnectDevice();
      setCloud(s);
      setMsg({ kind: "success", text: "已连接这台设备" });
      return s;
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      throw e;
    } finally {
      setBusy(false);
    }
  }

  async function logout() {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.cloudLogout();
      setCloud(s);
      setDashboard(null);
      setMsg({ kind: "success", text: "已退出云端账号；已托管任务继续运行" });
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      throw e;
    } finally {
      setBusy(false);
    }
  }

  return {
    cloud,
    dashboard,
    origin,
    setOrigin: editOrigin,
    code,
    setCode,
    busy,
    msg,
    time,
    saveOrigin,
    test,
    pair,
    unpair,
    sync,
    retryCreds,
    login,
    connectDevice,
    logout,
    reload,
    refreshDashboard,
  };
}
