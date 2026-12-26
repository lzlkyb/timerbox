import { useCallback, useEffect, useRef, useState } from "react";
import { dispatch as petEvent } from "../agent/petStore";
import { whileVisible } from "../panelActivity";
import { api, type AppCloudDashboard, type CloudMeta, type CloudState } from "../api";

export interface CloudCtl {
  cloud: CloudState | null;
  dashboard: AppCloudDashboard | null;
  dashboardError?: string;
  dashboardAt?: number;
  refreshing?: boolean;
  syncing?: boolean;
  origin: string;
  setOrigin: (value: string) => void;
  code: string;
  setCode: (value: string) => void;
  busy: boolean;
  msg: CloudFeedback | null;
  /** 时间戳 → 本地时间；0 表示从未同步过 */
  time: (ts: number) => string;
  saveOrigin: (raw: string) => Promise<void>;
  test: () => Promise<CloudMeta | null>;
  pair: () => Promise<void>;
  unpair: () => Promise<void>;
  sync: () => Promise<void>;
  /**
   * 重新上传「由云端执行」的凭据。上次没传上去（断网、站点会话过期、密码填错）
   * 之后用它补救，不必把任务关掉再开一次。
   */
  retryCreds: () => Promise<void>;
  login: (email: string, password: string) => Promise<CloudState>;
  /** 请求发送注册验证码，返回服务器提示语 */
  sendRegisterCode: (email: string) => Promise<string>;
  /** 邮箱验证码注册并登录；成功后的状态与 login 同形 */
  register: (
    email: string,
    code: string,
    password: string,
    terms: boolean,
    referralCode?: string,
  ) => Promise<CloudState>;
  /** 请求发送找回密码验证码，返回服务器提示语 */
  sendResetCode: (email: string) => Promise<string>;
  /** 邮箱验证码重置密码并登录；成功后的状态与 login 同形 */
  resetPassword: (email: string, code: string, password: string) => Promise<CloudState>;
  connectDevice: () => Promise<CloudState>;
  logout: () => Promise<void>;
  /** 后端状态变了（比如被吊销）：重读一遍 */
  reload: () => void;
  refreshDashboard: () => Promise<AppCloudDashboard | null>;
}

export interface CloudFeedback {
  kind: "success" | "error";
  text: string;
  syncFailure?: boolean;
}

/**
 * 云端控制面。地址默认由后端给（编译期常量），这里只保留用户输入；
 * 每次操作失败的原因都落在 `msg` 或状态里，面板看得见。
 */
export function useCloud(): CloudCtl {
  const [cloud, updateCloud] = useState<CloudState | null>(null);
  const [dashboard, setDashboard] = useState<AppCloudDashboard | null>(null);
  const [dashboardError, setDashboardError] = useState("");
  const [dashboardAt, setDashboardAt] = useState(0);
  const [refreshing, setRefreshing] = useState(false);
  const scope = useRef<{ key: string; email?: string | null } | null>(null);
  const reads = useRef(0);
  const requests = useRef(0);
  const setCloud = useCallback((s: CloudState) => {
    ++reads.current;
    const key = s.logged_in ? JSON.stringify([s.origin, s.account_email, s.device_id]) : "";
    // 退出或更换设备时立即作废在途请求，避免跨账号复用快照。
    if ((scope.current?.key ?? "") !== key) {
      scope.current = key ? { key, email: s.account_email } : null;
      ++requests.current;
      setDashboard(null);
      setDashboardAt(0);
      setDashboardError("");
      setRefreshing(false);
    }
    updateCloud(s);
  }, []);
  const [origin, setOrigin] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [syncing, setSyncing] = useState(false);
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
    setMsg(null);
    setOrigin(value);
  }

  const reload = useCallback(() => {
    const version = ++reads.current;
    api.getCloudState().then(s => { if (version === reads.current) setCloud(s); }).catch(() => {});
  }, [setCloud]);

  const refreshDashboard = useCallback(async () => {
    // 执行结束后的刷新可能由登录前的回调发起，按发请求时的账号校验。
    const session = scope.current;
    if (!session) return null;
    const version = ++requests.current;
    setRefreshing(true);
    try {
      const next = await api.getAppCloudDashboard();
      if (version !== requests.current) return null;
      if (session.email && next.email !== session.email) throw new Error("云端账号已变化，请重新登录");
      setDashboard(next);
      setDashboardError("");
      setDashboardAt(Date.now());
      return next;
    } catch (error) {
      if (version === requests.current) setDashboardError(String(error));
      return null;
    } finally {
      if (version === requests.current) setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    const version = ++reads.current;
    api
      .getCloudState()
      .then((s) => {
        if (version !== reads.current) return;
        setCloud(s);
        setOrigin(s.origin);
      })
      .catch((e) => setMsg({ kind: "error", text: `读取云端状态失败: ${e}` }));
  }, []);

  useEffect(() => {
    if (!cloud?.logged_in) return;
    return whileVisible(refreshDashboard, 30_000, true);
  }, [cloud?.logged_in, cloud?.account_email, cloud?.origin, cloud?.device_id, cloud?.last_sync, refreshDashboard]);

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
      if (version !== feedbackVersion.current) return null;
      return await api.testCloud(cloud?.paired ? cloud.origin : origin);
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
    setSyncing(true);
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.syncNow();
      setCloud(s);
      const ok = !s.last_error;
      setMsg(ok ? { kind: "success", text: "同步完成" } : null);
      petEvent({ type: "result", ok, now: Date.now() });
    } catch (e) {
      setMsg({ kind: "error", text: String(e), syncFailure: true });
      reload();
      petEvent({ type: "result", ok: false, now: Date.now() });
    } finally {
      setSyncing(false);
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

  async function sendRegisterCode(email: string): Promise<string> {
    setBusy(true);
    setMsg(null);
    try {
      const message = await api.cloudRegisterCode(email);
      setMsg({ kind: "success", text: message });
      return message;
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      throw e;
    } finally {
      setBusy(false);
    }
  }

  async function register(
    email: string,
    code: string,
    password: string,
    terms: boolean,
    referralCode?: string,
  ): Promise<CloudState> {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.cloudRegister({ email, code, password, terms, referralCode });
      setCloud(s);
      // 注册成功后明确告知赠送的会员（方案 §9.3）；旧服务端没有 register_gift 字段时只报注册成功
      const base = s.paired ? "已注册并连接这台设备" : "已注册并登录云端账号";
      const gift = s.register_gift;
      setMsg({
        kind: "success",
        text: gift?.granted ? `${base}，已赠送 ${gift.months} 个月 ${gift.tier_name} 会员` : base,
      });
      return s;
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      throw e;
    } finally {
      setBusy(false);
    }
  }

  async function sendResetCode(email: string): Promise<string> {
    setBusy(true);
    setMsg(null);
    try {
      const message = await api.cloudPasswordResetCode(email);
      setMsg({ kind: "success", text: message });
      return message;
    } catch (e) {
      setMsg({ kind: "error", text: String(e) });
      throw e;
    } finally {
      setBusy(false);
    }
  }

  async function resetPassword(email: string, code: string, password: string): Promise<CloudState> {
    setBusy(true);
    setMsg(null);
    try {
      const s = await api.cloudPasswordReset({ email, code, password });
      setCloud(s);
      setMsg({ kind: "success", text: s.paired ? "密码已重置并连接这台设备" : "密码已重置并登录云端账号" });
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
    dashboardAt,
    dashboardError,
    syncing,
    refreshing,
    origin,
    setOrigin: editOrigin,
    code,
    setCode,
    busy,
    // 同步失败后重读到同一原因时，由面板中的持久告警接管提示。
    msg: msg?.syncFailure && msg.text === cloud?.last_error ? null : msg,
    time,
    saveOrigin,
    test,
    pair,
    unpair,
    sync,
    retryCreds,
    login,
    sendRegisterCode,
    register,
    sendResetCode,
    resetPassword,
    connectDevice,
    logout,
    reload,
    refreshDashboard,
  };
}
