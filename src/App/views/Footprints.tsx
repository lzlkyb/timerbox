import { useMemo, useState } from "react";
import { Award, Download, Footprints as Steps } from "lucide-react";
import type { RunRecord } from "../../api";
import { activity } from "../../activity";
import { useLocalDay } from "../../useNow";
import { downloadBlob } from "../../download";
import "./footprints.css";

type Report = ReturnType<typeof activity>;

/** 只绘制聚合数字和日期。用户自定义的任务、账号、站点名称不进入可分享图片。 */
function saveCard(report: Report, day: string, fail: () => void) {
  const canvas = document.createElement("canvas");
  canvas.width = 1080;
  canvas.height = 620;
  const ctx = canvas.getContext("2d");
  if (!ctx) return fail();
  const sky = ctx.createLinearGradient(0, 0, 1000, 600);
  sky.addColorStop(0, "#fff9ea");
  sky.addColorStop(1, "#ffd896");
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, 1080, 620);
  ctx.fillStyle = "#fff5cd";
  ctx.beginPath(); ctx.arc(875, 300, 124, 0, Math.PI * 2); ctx.fill();
  ctx.fillStyle = "#f9bd7b";
  ctx.fill(new Path2D("M0 480 Q240 342 430 428 T790 390 T1080 325 V620 H0Z"));
  ctx.fillStyle = "#ec9b5c";
  ctx.fill(new Path2D("M0 548 Q250 433 510 510 T925 465 T1080 439 V620 H0Z"));
  ctx.fillStyle = "#573314";
  const line = (value: string, y: number, size: number) => {
    ctx.font = "600 " + size + "px Microsoft YaHei UI, sans-serif";
    ctx.fillText(value, 68, y, 944);
  };
  line("TimerBox  /  我的足迹", 90, 34);
  line("成功执行 " + report.done.toLocaleString() + " 次", 216, 72);
  line("执行 " + report.total + " 次    ·    云端 " + report.cloud + " 次    ·    连续成功 " + report.streak + " 天", 290, 30);
  line(report.days[0].day + "  —  " + day + "    /    按本机保留记录统计", 562, 24);
  canvas.toBlob(blob => blob ? downloadBlob(blob, "TimerBox-" + day + "-" + report.days.length + "d.png") : fail());
}

export function ActivityBars({ days }: Pick<Report, "days">) {
  const max = Math.max(1, ...days.map(d => d.count));
  return <div className="activity-bars" aria-label="每日执行次数">
    {days.map(({ day, count, done }, i) => {
      const label = day + " · 执行 " + count + " 次，成功 " + done + " 次";
      return <div key={day} title={label} aria-label={label} role="img">
        <span><i style={{ height: count / max * 100 + "%", opacity: count ? 1 : .25 }} /></span>
        <small>{days.length === 7 || i % 5 === 0 || i === days.length - 1 ? day.slice(8) : ""}</small>
      </div>;
    })}
  </div>;
}

export default function Footprints({ logs }: { logs: RunRecord[] }) {
  const [period, setPeriod] = useState(7);
  const [error, setError] = useState(false);
  const today = useLocalDay();
  const report = useMemo(() => activity(logs, today, period), [logs, today, period]);
  return <section className="footprints panel" aria-label="我的足迹">
    <div className="footprint-head">
      <Steps size={18} /><strong>我的足迹</strong>
      {[7, 30].map(n => <button key={n} aria-pressed={period === n} onClick={() => setPeriod(n)}>近 {n} 天</button>)}
      <button disabled={!report.total} onClick={() => { setError(false); saveCard(report, today, () => setError(true)); }}><Download size={14}/>保存成就卡</button>
    </div>
    {error && <p role="alert">图片生成失败，请重试。</p>}
    <div className="footprint-body">
      <div><small>{report.days[0].day} — {today}</small>
        <h2>成功执行 <b>{report.done}</b> 次</h2>
        <span>共 {report.total} 次 · 云端 {report.cloud} 次 · 失败或待核实 {report.attention} 次</span>
      </div>
      <ActivityBars days={report.days} />
    </div>
    {report.rewards.size > 0 && <div className="footprint-rewards">{[...report.rewards].map(([label, value]) =>
      <span key={label}>{label} <b>+{value.toLocaleString("zh-CN")}</b></span>)}</div>}
    <div className="footprint-badges">
      <span data-earned={report.streak >= 30}><Award size={16}/>连续成功 {report.streak} / 30 天</span>
      <span data-earned={report.lifetime >= 1000}><Award size={16}/>累计成功 {report.lifetime} / 1,000 次</span>
      <span data-earned={report.cloudDone}><Award size={16}/>{report.cloudDone ? "首次云端成功" : "等待首次云端成功"}</span>
    </div>
    <small>基于本机保留的全部日志，含已同步的云端记录。奖励按账号与业务日去重，徽章不限周期。</small>
  </section>;
}
