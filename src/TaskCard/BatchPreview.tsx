import { useEffect, useState } from "react";
import { api, type TaskConfig } from "../api";
import PlanDrawer from "./PlanDrawer";

export default function BatchPreview({ tasks, running, close, run }: {
  tasks: TaskConfig[];
  running: boolean;
  close: () => void;
  run: (ids: string[]) => void;
}) {
  const [ids, setIds] = useState<string[]>([]);
  const [message, setMessage] = useState("正在核对本机任务…");
  useEffect(() => {
    let active = true;
    api.previewRunNow().then((result) => {
      if (!active) return;
      setIds(result);
      setMessage("");
    }).catch(() => { if (active) setMessage("无法读取本机任务，请关闭后重试。"); });
    return () => { active = false; };
  }, []);
  const included = tasks.filter(t => t.enabled && !t.cloud && ids.includes(t.id));
  return <PlanDrawer title="执行本机任务" close={close}>
    <p>执行范围与当前筛选无关。云端、暂停、交接中及不满足执行条件的任务将跳过。</p>
    {message ? <p role="status">{message}</p> : <>
      <p className="hint">可执行 {included.length} 项 · 跳过 {tasks.length - included.length} 项</p>
      {included.map(t => <div className="agenda-row" key={t.id}>{t.name}{t.kind === "manual-checkin" && "（仅提醒）"}</div>)}
      <button type="button" className="btn btn-primary" disabled={!included.length || running}
        onClick={() => { close(); run(included.map(t => t.id)); }}>确认执行 {included.length} 项</button>
    </>}
  </PlanDrawer>;
}
