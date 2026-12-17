import { Cloud, Ellipsis, Play } from "lucide-react";
import { useState } from "react";
import { cloudProgress, displayTime, nextCloudTime, type CloudSnapshot, type CloudTask } from "../planState";
import PlanDrawer from "./PlanDrawer";
import Receipt, { type ReceiptControl } from "./任务回执";

export default function RemoteTask({ task, snapshot, onRun, receipt }: {
  receipt: ReceiptControl;
  task: CloudTask;
  snapshot?: CloudSnapshot;
  onRun: (device: number, id: string) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [sending, setSending] = useState(false);
  const info = cloudProgress(snapshot);
  const times = task.schedule?.times ?? [];
  const device = task.device_name || "其他设备";
  const blocked = sending || info.busy || !task.enabled || task.device_id == null;
  async function run() {
    if (blocked || task.device_id == null) return;
    setSending(true);
    try { await onRun(task.device_id, task.local_id); }
    finally { setSending(false); }
  }
  return <div className="task remote-task">
    <div className="task-head">
      <div className="task-identity">
        <span className="task-tile cloud-color"><Cloud size={19} /></span>
        <div className="task-main">
          <button className="task-name" onClick={() => setOpen(true)}>{task.name}</button>
          <div className="task-tags"><span className="tag tag-cloud"><Cloud size={12} />云端</span><span>{device}</span></div>
        </div>
      </div>
      <button className="task-meta" onClick={() => setOpen(true)}>
        <strong>{task.enabled ? nextCloudTime(task.next_run_at) : "已暂停"}</strong>
        <span>{times.length > 1 ? times.length + " 个时点" : times[0] ? "计划 " + times[0] : "暂无计划"}</span>
      </button>
      <button className="task-result" aria-expanded={receipt.selected} onClick={receipt.toggle} title="查看执行回执">
        <strong className={info.attention ? "warn" : ""}>{info.label || "待同步结果"}</strong>
        <span>{info.retry || displayTime(info.at) || "来自其他设备"}</span>
      </button>
      <div className="task-actions">
        {info.uncertain ? <button className="btn btn-ghost btn-sm" onClick={() => setOpen(true)}>查看结果</button> :
          <button className="btn btn-ghost btn-sm" onClick={run} disabled={blocked}><Play size={14} />{sending ? "提交中" : "执行"}</button>}
        <button className="icon-btn" aria-label="查看云端任务详情" onClick={() => setOpen(true)}><Ellipsis size={17} aria-hidden="true" /></button>
      </div>
    </div>
    {receipt.selected && !open && <Receipt control={receipt} title={task.name} onDetails={() => setOpen(true)}
      subtitle={[device, "云端执行", task.enabled ? nextCloudTime(task.next_run_at) : "已暂停"].join(" · ")}>
      <div className="drawer-result">
        <strong className={info.attention ? "warn" : ""}>{info.label || "待同步结果"}</strong>
        <p>{displayTime(info.at)} {info.retry}</p>
        <p>{info.detail || "尚未收到详细回执"}</p>
      </div>
    </Receipt>}
    {open && <PlanDrawer title="云端任务详情" close={() => setOpen(false)}>
      <h3>{task.name}</h3>
      <p>来自{device}，请在来源设备修改计划和执行位置。</p>
      <h3>执行计划 · {task.timezone || "时区待同步"}</h3>
      <p>{times.join(" · ") || "暂无计划"}</p>
      <h3>{info.label || "暂无结果"} {displayTime(info.at)}</h3>
      {info.retry && <p>{info.retry}</p>}
      <p>{info.detail || "尚未收到详细回执"}</p>
      {info.busy && snapshot?.run && <p>上次执行 · {displayTime(snapshot.run.created_at)} · {snapshot.run.detail}</p>}
    </PlanDrawer>}
  </div>;
}
