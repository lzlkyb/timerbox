import { useCallback, useEffect, useState } from "react";
import { api, type CloudState } from "../api";

export interface CloudCtl {
  cloud: CloudState | null;
  origin: string;
  setOrigin: (value: string) => void;
  code: string;
  setCode: (value: string) => void;
  busy: boolean;
  msg: string;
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
  /** 后端状态变了（比如被吊销）：重读一遍 */
  reload: () => void;
}

/**
 * 云端控制面。地址默认由后端给（编译期常量），这里只保留用户输入；
 * 每次操作失败的原因都落在 `msg` 或状态里，面板看得见。
 */
export function useCloud(): CloudCtl {
  const [cloud, setCloud] = useState<CloudState | null>(null);
  const [origin, setOrigin] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState("");

  const reload = useCallback(() => {
    api.getCloudState().then(setCloud).catch(() => {});
  }, []);

  useEffect(() => {
    api
      .getCloudState()
      .then((s) => {
        setCloud(s);
        setOrigin(s.origin);
      })
      .catch((e) => setMsg(`读取云端状态失败: ${e}`));
  }, []);

  function time(ts: number): string {
    return ts > 0 ? new Date(ts * 1000).toLocaleString() : "从未";
  }

  async function saveOrigin(raw: string) {
    try {
      const s = await api.setCloudOrigin(raw);
      setCloud(s);
      setOrigin(s.origin);
      setMsg(raw.trim() === "" ? "已恢复默认服务器" : "服务器地址已保存");
    } catch (e) {
      setMsg(String(e));
    }
  }

  async function test() {
    setBusy(true);
    setMsg("");
    try {
      const meta = await api.testCloud(origin);
      setMsg(`连接成功：${meta.service} ${meta.version}`);
    } catch (e) {
      setMsg(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function pair() {
    setBusy(true);
    setMsg("");
    try {
      const s = await api.pairDevice(origin, code.trim(), "");
      setCloud(s);
      setCode("");
      setMsg("已连接云端");
    } catch (e) {
      setMsg(String(e));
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
      setMsg("已断开云端连接");
    } catch (e) {
      setMsg(String(e));
      // 断开本身已经完成、只是收尾没做干净（服务器上的凭据没删掉）时，后端也走错误通道。
      // 所以这里要重读状态：面板不能还显示着「已连接」
      reload();
    } finally {
      setBusy(false);
    }
  }

  async function sync() {
    setBusy(true);
    setMsg("");
    try {
      const s = await api.syncNow();
      setCloud(s);
      setMsg("同步完成");
    } catch (e) {
      setMsg(String(e));
      reload();
    } finally {
      setBusy(false);
    }
  }

  async function retryCreds() {
    setBusy(true);
    setMsg("");
    try {
      const s = await api.retryCloudCredentials();
      setCloud(s);
      setMsg("云端登录信息已更新");
    } catch (e) {
      // 部分成功也算失败：没传上去的那几份原因在后端的 cred_error 上，重读一遍就显示出来
      setMsg(String(e));
      reload();
    } finally {
      setBusy(false);
    }
  }

  return {
    cloud,
    origin,
    setOrigin,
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
    reload,
  };
}
