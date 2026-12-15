import { useCallback, useEffect, useRef, useState } from "react";
import { api, type CloudMeta, type CloudState } from "../../api";
import type { CloudCtl } from "../useCloud";

function incompatibility(meta: CloudMeta) {
  if (meta.service !== "timerbox-cloud") return "这个地址不是 TimerBox 云端";
  if (meta.api_version == null) return "缺少 API 版本，无法确认兼容性";
  if (meta.api_version !== 1) return `API ${meta.api_version} 不兼容，当前需要 API 1`;
  if (!meta.snapshot_schema) return "缺少快照协议，无法确认任务交接兼容性";
  if (meta.snapshot_schema < 2) return `快照协议 ${meta.snapshot_schema} 不兼容，任务交接需要版本 2 或更高`;
  return "";
}

interface Result {
  target: string;
  manual: boolean;
  loading?: boolean;
  meta?: CloudMeta | null;
  error?: string;
}

export default function CloudVersion({ cloud, state }: { cloud: CloudCtl; state: CloudState }) {
  const connected = state.paired || (state.logged_in && state.origin === cloud.origin);
  const auto = connected && (!!state.origin || !state.default_is_placeholder);
  const target = JSON.stringify([state.paired, state.logged_in, state.origin, state.default_origin, cloud.origin]);
  const [result, setResult] = useState<Result>();
  const request = useRef(0);
  const read = useCallback(async (pending: Promise<CloudMeta | null>, manual: boolean) => {
    const id = ++request.current;
    setResult({ target, manual, loading: true });
    try {
      const meta = await pending;
      if (request.current === id) setResult({ target, manual, meta });
    } catch (e) {
      if (request.current === id) setResult({ target, manual, error: String(e) });
    }
  }, [target]);

  useEffect(() => {
    // 自动读取不占用同步、断开等操作。切走再切回同一地址也要丢弃原请求。
    if (auto) void read(api.testCloud(state.origin), false);
    else setResult(undefined);
    return () => { ++request.current; };
  }, [auto, state.origin, read]);

  const { meta, manual, loading, error } = result?.target === target ? result : {};
  const issue = meta ? incompatibility(meta) : error;
  const build = meta?.built_at && new Date(meta.built_at);
  return (
    <div className="setting-row">
      <div className="cloud-version">
        <strong>云端版本 {manual && !issue ? "" : meta?.version}</strong>
        {loading && <p>正在读取云端版本…</p>}
        {!loading && !meta && !issue && <p>尚未测试，点击「测试连接」查看版本和兼容状态。</p>}
        {meta && <>
          <p>API {meta.api_version ?? "未提供"} · 快照协议 {meta.snapshot_schema || "未提供"}</p>
          {meta.revision && <p>修订号 {meta.revision}</p>}
          {build && Number.isFinite(build.getTime()) && (
            <p>构建时间 <time dateTime={meta.built_at!}>{build.toLocaleString()}</time></p>
          )}
        </>}
        {issue ? <span className="cloud-msg-error" role="alert">{issue}</span> : meta && (
          <span className="cloud-msg-success" role="status">
            {manual && <>连接成功：{meta.service} {meta.version} · </>}协议兼容
          </span>
        )}
      </div>
      <button className="btn" onClick={() => void read(cloud.test(), true)} disabled={cloud.busy || loading}>测试连接</button>
    </div>
  );
}
