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
  const skipped = tasks.filter(t => !included.some(item => item.id === t.id));
  function skipReason(task: TaskConfig) {
    if (task.cloud) return "已由云端执行";
    if (!task.enabled) return "任务已暂停";
    if (!task.schedule.times.length) return "未设置执行时间";
    return "本次预检未纳入";
  }
  function toggle(id: string) { setIds(current => current.includes(id) ? current.filter(item => item !== id) : [...current, id]); }
  return <PlanDrawer title="执行本机任务" close={close}>
    <p>执行范围与当前筛选无关。可在预检结果中调整本次执行范围。</p>
    {message ? <p role="status">{message}</p> : <>
      <p className="hint">本次执行 {included.length} 项 · 跳过 {skipped.length} 项</p>
      {tasks.map(t => {
        const runnable = included.some(item => item.id === t.id);
        const eligible = t.enabled && !t.cloud && ids.includes(t.id);
        return <label className="agenda-row batch-preview-row" key={t.id}>
          <input type="checkbox" checked={runnable} disabled={!eligible && !runnable} onChange={() => toggle(t.id)} />
          <span>{t.name}{t.kind === "manual-checkin" && "（仅提醒）"}</span>
          {!runnable && <small>{skipReason(t)}</small>}
        </label>;
      })}
      <button type="button" className="btn btn-primary" disabled={!included.length || running}
        onClick={() => { close(); run(included.map(t => t.id)); }}>确认执行 {included.length} 项</button>
    </>}
  </PlanDrawer>;
}
