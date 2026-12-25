import { useEffect, useState, type SyntheticEvent } from "react";
import { CalendarClock, ChevronLeft, ChevronRight, History, Pause, Play } from "lucide-react";
import type { RunRecord, TaskConfig } from "./api";
import SiteLogo from "./brand/SiteLogo";
import { siteBrand } from "./brand/sites";
import { checkinDetail } from "./checkin";
import { runVerdict } from "./执行明细";
import { whileVisible } from "./panelActivity";

interface Props {
  events: RunRecord[];
  tasks: TaskConfig[];
  active: boolean;
  back: () => void;
  onLocate: (id: string) => void;
  onViewLog: (id: string) => void;
}

function nameOf(run: RunRecord) {
  const name = run.task_name || run.checkin?.site || "执行记录";
  const account = run.checkin?.account || (run.results.length === 1 ? run.results[0].user : "");
  return account && !name.includes(account) ? name + " · " + account : name;
}

export default function Replay({ events, tasks, active, back, onLocate, onViewLog }: Props) {
  // 按回执而非数组下标定位，补拉记录时仍停在正在查看的账号。
  const last = events.length - 1;
  const [selected, select] = useState(events[last].id);
  const [playing, play] = useState(false);
  const index = events.findIndex(e => e.id === selected);
  const i = index < 0 ? last : index;
  const run = events[i];
  const next = events[i + 1]?.id;
  useEffect(() => {
    if (!playing) return;
    if (!active || !next) { play(false); return; }
    return whileVisible(() => select(next), 2400);
  }, [active, playing, next]);
  // 查看任务后可能只露出时间轴。只在用户操作结束后回到摘要，避免自动播放抢走滚动位置。
  function revealSummary(event: SyntheticEvent<HTMLDivElement>) {
    event.currentTarget.closest(".schedule-board")?.scrollIntoView?.({ block: "nearest" });
  }
  function move(to: number) {
    play(false);
    select(events[to].id);
  }
  const { failed, pending, summary, status } = runVerdict(run);
  const parts = summary.split(" · ");
  const gain = failed || pending ? undefined : parts.find(part => /^(获得 |本次净增 )/.test(part));
  const detail = failed || pending
    ? run.checkin ? checkinDetail(run.checkin.outcome) : run.results.find(row => !row.success)?.message
    : parts.filter(part => part !== gain && part !== status).join(" · ");
  const position = (n: number) => (last ? n / last * 100 : 50) + "%";
  return <>
    <div className="replay-summary" key={run.id} aria-live="polite">
      <div className="replay-caption"><History size={14} />执行回放 {i + 1} / {events.length}
        <span>{run.trigger === "云端" ? "云端" : "本地"} · {run.time.slice(5, 16)}</span>
        <button onClick={() => { play(false); onViewLog(run.id); }}>本次明细<ChevronRight size={13} /></button>
      </div>
      <b title={nameOf(run)}>{nameOf(run)}</b>
      <div className="replay-value" title={summary}>
        <strong className={failed || pending ? "warn" : ""}>{gain?.replace(/^(获得 |本次净增 )/, "+") ?? status}</strong>
        {detail && <span title={detail}>{detail}</span>}
      </div>
    </div>
    <div className="replay-links">
      <button onClick={back}><CalendarClock size={14} />返回计划</button>
      {tasks.some(t => t.id === run.task_id) && <button onClick={() => { play(false); onLocate(run.task_id); }}>查看任务</button>}
    </div>
    <div className="replay-controls" onClick={revealSummary} onKeyUp={revealSummary}>
      <button className="replay-play" aria-label={playing ? "暂停回放" : "播放回放"} disabled={!last}
        onClick={() => { if (i === last) select(events[0].id); play(!playing); }}>
        {playing ? <Pause size={16} /> : <Play size={16} />}
      </button>
      <div className="replay-track" onPointerMove={e => {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const rect = e.currentTarget.getBoundingClientRect();
        move(Math.max(0, Math.min(last, Math.round((e.clientX - rect.left) / rect.width * last))));
      }}>
        <div style={{ width: position(i) }} />
        <input aria-label="拖动回放进度" aria-valuetext={nameOf(run)} type="range" min={0} max={last} value={i}
          disabled={!last} onChange={e => move(+e.target.value)} />
        {events.map((event, j) => {
          const brand = siteBrand(event.checkin?.template_id ?? (event.results.length ? "zepp-step" : null));
          const verdict = runVerdict(event);
          return <button key={event.id} className="replay-point" aria-pressed={j === i}
            title={nameOf(event) + " · " + event.time + " · " + verdict.summary}
            aria-label={nameOf(event) + " · " + event.time.slice(5, 16) + " · " + verdict.status}
            style={{ left: position(j) }} onPointerDown={e => {
              if (e.button !== 0) return;
              e.currentTarget.parentElement?.setPointerCapture(e.pointerId);
              move(j);
            }} onClick={e => { if (!e.detail) move(j); }}>
            <span>{brand ? <SiteLogo brand={brand} size="xs" /> : nameOf(event)[0]}
              {(verdict.failed || verdict.pending) && <i>!</i>}</span>
            <time>{event.time.slice(11, 16)}</time>
          </button>;
        })}
      </div>
      <button aria-label="上一条" disabled={!i} onClick={() => move(i - 1)}><ChevronLeft size={16} /></button>
      <button aria-label="下一条" disabled={i === last} onClick={() => move(i + 1)}><ChevronRight size={16} /></button>
    </div>
  </>;
}
