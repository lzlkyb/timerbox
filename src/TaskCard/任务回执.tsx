import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { CircleAlert, History, X } from "lucide-react";
import type { RunRecord } from "../api";
import { checkinDetail, checkinTone, retryText } from "../checkin";
import { displayTime, type cloudProgress } from "../planState";
import { animateUI } from "../motion";
import { balanceText, runVerdict, skippedStep, stepText, uncertainStep, zeppDeviceStatus } from "../执行明细";
import "./receipt.css";

function Readings({ text }: { text: string }) {
  return text && <div className="receipt-readings">
    {text.split(" · ").map((entry, i) => <span key={i}>{entry}</span>)}
  </div>;
}

function Reason({ text }: { text: string }) {
  return <div className="receipt-reason">
    <strong><CircleAlert size={14} aria-hidden="true" />失败原因</strong>
    <p>{text || "未收到具体原因"}</p>
  </div>;
}

function Advice({ children }: { children: ReactNode }) {
  return <p className="receipt-advice"><b>下一步</b>{children}</p>;
}

function StepHelp({ record, detail, written }: { record?: RunRecord; detail?: string; written: boolean }) {
  const device = zeppDeviceStatus(record, detail);
  if (device.state === "unbound") return <p className="zepp-device-line unbound">
    设备：未绑定，微信运动不会同步。请检查自动绑定设置。
  </p>;
  return <>
    {device.state === "bound" && <p className="zepp-device-line">
      <span>设备：{device.device}</span><span className="zepp-badge">已绑定</span>
      {device.autoBound && <span>本次自动绑定</span>}
    </p>}
    {written && <p className="zepp-aftercare">微信运动未同步？请在 Zepp Life「我的 → 第三方接入」检查微信绑定。</p>}
  </>;
}

export function LocalResult({ record, zepp, historical, previous, acknowledged, uncertain, retrying }: {
  record: RunRecord;
  zepp: boolean;
  historical: boolean;
  previous: boolean;
  acknowledged: boolean;
  uncertain: boolean;
  retrying: boolean;
}) {
  const { checkin, results } = record;
  const { status, failed, pending, summary } = runVerdict(record);
  const multiple = results.length > 1;
  const account = checkin?.account || (!multiple && results[0]?.user);
  const warning = !historical && !acknowledged && (failed || pending);
  const written = !failed && !pending && record.success > 0 && results.length > 0 &&
    results.every(r => r.success && !skippedStep(r) && r.cloud_step != null);
  const ok = checkin ? checkinTone(checkin.outcome) === "ok" : written;
  const retry = checkin && retryText(checkin);
  const advice = previous || historical || acknowledged ? null
    : uncertain && zepp ? "请先在 Zepp Life 核对当天步数，避免重复提交。"
    : uncertain && checkin ? "后台会自动核对站点状态，无需重复签到。"
    : !failed ? null
    : checkin?.outcome.code === "needs-auth" ? "请重新授权该账号。"
    : retry ? retry + "后再试。"
    : retrying ? "已安排重试，无需手动执行。"
    : zepp ? "先在 Zepp Life 核对步数，确认未写入后再重试。"
    : "请到站点核对签到状态，再决定是否重试。";

  return <>
    <strong className={warning ? "warn" : ok && !historical ? "ok" : ""}>
      {historical && "历史账号记录 · "}{acknowledged ? "已核对" : status}
    </strong>
    <p className="receipt-time">{[record.time, record.trigger, account && account !== record.task_name && account].filter(Boolean).join(" · ")}</p>
    {multiple && <p>{summary}</p>}
    {checkin ? <>
      {failed ? <Reason text={checkinDetail(checkin.outcome)} /> : <p>{checkinDetail(checkin.outcome)}</p>}
      <Readings text={balanceText(checkin, true)} />
    </> : results.map((row, index) => {
      const error = !row.success && !uncertainStep(row) && !skippedStep(row);
      return <div key={index} className="receipt-account">
        {multiple && <b>{row.user} · {error ? "失败" : uncertainStep(row) ? "待核实" : skippedStep(row) ? "已跳过" : "成功"}</b>}
        {error ? <Reason text={row.message} /> : <p>{row.message}</p>}
        <Readings text={stepText(row, true)} />
      </div>;
    })}
    {advice && <Advice>{advice}</Advice>}
    {zepp && !multiple && !historical && !previous && <StepHelp record={record} written={written} />}
  </>;
}

export function CloudResult({ info, zepp, historical = false }: {
  info: ReturnType<typeof cloudProgress>;
  zepp: boolean;
  historical?: boolean;
}) {
  const failed = info.attention && !info.uncertain && !info.busy;
  const advice = historical || info.busy ? null
    : info.label === "需重新授权" ? "请在来源设备重新授权。"
    : info.label === "配额已用完" ? "请到云端中心查看可用额度。"
    : info.label === "待重试" ? "请等待云端重试。"
    : !info.attention ? null
    : zepp ? "请先在 Zepp Life 核对当天步数，避免重复提交。"
    : "请先到站点核对签到结果，避免重复提交。";
  return <>
    <strong className={info.attention && !historical ? "warn" : ""}>
      {historical && "历史账号记录 · "}{info.label || "待同步结果"}
    </strong>
    <p className="receipt-time">{[displayTime(info.at), info.account, info.retry].filter(Boolean).join(" · ")}</p>
    {failed ? <Reason text={info.detail ?? ""} /> : <p>{info.detail || "尚未收到详细回执"}</p>}
    {advice && <Advice>{advice}</Advice>}
    {zepp && !historical && !info.busy && <StepHelp detail={info.detail} written={info.label === "成功"} />}
  </>;
}

export interface ReceiptControl {
  selected: boolean;
  dock: HTMLElement | null;
  toggle: () => void;
}

export default function Receipt({ control, title, subtitle, children, onDetails }: {
  control: ReceiptControl;
  title: string;
  subtitle: string;
  children: ReactNode;
  onDetails: () => void;
}) {
  const [wide, setWide] = useState(false);
  const panel = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    // 侧栏开合也会改变任务列表可用宽度，不能只根据窗口判断。
    const area = control.dock?.parentElement;
    if (!area || typeof ResizeObserver === "undefined") return;
    const measure = () => setWide(area.clientWidth >= 1016);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(area);
    return () => observer.disconnect();
  }, [control.dock]);
  useLayoutEffect(() => {
    if (!wide) panel.current?.scrollIntoView?.({ block: "nearest" });
    animateUI(panel.current, [
      { opacity: .45, transform: wide ? "translateX(8px)" : "translateY(-4px)" },
      { opacity: 1, transform: "none" },
    ], 200);
  }, [wide]);

  const content = <aside ref={panel} className="task-receipt" aria-label={title + "的执行回执"}>
    <div className="receipt-heading"><History size={15} aria-hidden="true" />执行回执
      <button className="icon-btn" aria-label="收起回执" onClick={() => {
        document.querySelector<HTMLButtonElement>('.task-result[aria-expanded="true"]')?.focus({ preventScroll: true });
        control.toggle();
      }}><X size={16} aria-hidden="true" /></button>
    </div>
    <h2>{title}</h2><p className="hint">{subtitle}</p>
    {children}
    <button className="btn btn-ghost btn-sm" onClick={onDetails}>查看任务详情</button>
  </aside>;
  // 回执沿用任务卡对账号和执行状态的判断，两种布局只挂载一份内容。
  return wide && control.dock ? createPortal(content, control.dock) : content;
}
