import { usePageScene } from "./agent/pageCompanion";
import { useEffect, useLayoutEffect, useRef, useState, type SyntheticEvent } from "react";
import { CalendarClock, ChevronLeft, ChevronRight, History, Pause, Play } from "lucide-react";
import type { RunRecord } from "./api";
import SiteLogo from "./brand/SiteLogo";
import { siteBrand } from "./brand/sites";
import { runState } from "./activity";
import { checkinDetail } from "./checkin";
import { runVerdict } from "./执行明细";
import { whileVisible } from "./panelActivity";
import { animateUI, motionAllowed } from "./motion";

interface Props {
  events: RunRecord[];
  receipts: ReadonlyMap<string, RunRecord>;
  taskFor: (id: string) => { problem: boolean } | undefined;
  active: boolean;
  back: () => void;
  onLocate: (id: string) => void;
  onViewLog: (id: string) => void;
  onOpenLogs?: () => void;
  onLatest?: () => void;
}

/** 回放时间轴和新结果提示共用同一份任务、账号标识。 */
export function replayName(run: RunRecord) {
  const name = run.task_name || run.checkin?.site || "执行记录";
  const account = run.checkin?.account || (run.results.length === 1 ? run.results[0].user : "");
  return account && !name.includes(account) ? name + " · " + account : name;
}

function Gain({ text, active }: { text: string; active: boolean }) {
  const ref = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    const match = /^[+]([0-9,]+)( .+)$/.exec(text);
    if (!el) return;
    if (!active || !match || !motionAllowed()) { el.textContent = text; return; }
    const amount = Number(match[1].replace(/,/g, ""));
    if (!Number.isSafeInteger(amount) || amount < 2) return;
    // 动画只改变视觉数字，读屏始终读最终回执，避免播报中间值。
    const format = new Intl.NumberFormat("zh-CN");
    const start = performance.now();
    let frame: number;
    const tick = (now: number) => {
      if (!motionAllowed()) { el.textContent = text; return; }
      const progress = Math.min(1, Math.max(0, (now - start) / 360));
      el.textContent = progress === 1 ? text : "+" + format.format(Math.round(amount * (1 - (1 - progress) ** 3))) + match[2];
      if (progress < 1) frame = requestAnimationFrame(tick);
    };
    tick(start);
    return () => cancelAnimationFrame(frame);
  }, [text, active]);
  return <strong ref={ref} aria-label={text}>{text}</strong>;
}

export default function Replay(props: Props) {
  usePageScene(props.active && !props.events.length, "plan", "replay");
  if (!props.events.length) return <div className="replay-empty">
    <History size={24} /><b>还没有执行记录</b>
    <span>本地任务完成或云端记录同步后，就能在这里回放。</span>
    <button className="valley-enter" onClick={props.back}>返回计划</button>
  </div>;
  return <Playback {...props} />;
}

function Playback({ events: recent, receipts, taskFor, active, back, onLocate, onViewLog, onOpenLogs, onLatest }: Props) {
  // 按回执而非数组下标定位，补拉记录时仍停在正在查看的账号。
  const last = recent.length - 1;
  const [selected, select] = useState(recent[last].id);
  const [playing, play] = useState(false);
  const index = recent.findIndex(e => e.id === selected);
  // 新回执挤满时间轴时暂留当前项；切换后恢复最近六条，不保留已删除的日志。
  const pinned = index < 0 ? receipts.get(selected) : undefined;
  const events = pinned ? [pinned, ...recent.slice(1)] : recent;
  const i = pinned ? 0 : index < 0 ? last : index;
  const run = events[i];
  const summaryRef = useRef<HTMLDivElement>(null);
  const previous = useRef(run);
  useLayoutEffect(() => {
    if (active && previous.current.id !== run.id) {
      const x = run.time < previous.current.time ? -6 : 6;
      animateUI(summaryRef.current, [{ transform: "translateX(" + x + "px)", opacity: .55 }, { transform: "none", opacity: 1 }]);
    }
    previous.current = run;
  }, [active, run]);
  const task = taskFor(run.task_id);
  const next = events[i + 1]?.id;
  useEffect(() => {
    if (active && !next) onLatest?.();
  }, [active, next, onLatest]);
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
  const confirmed = runState(run) === "done";
  usePageScene(active, "plan", failed ? "replayFailed" : pending ? "replayPending" : confirmed ? "replayOK" : "replay", run.id);
  const parts = summary.split(" · ");
  const gain = failed || pending ? undefined : parts.find(part => /^(获得 |本次净增 )/.test(part));
  const detail = failed || pending
    ? run.checkin ? checkinDetail(run.checkin.outcome) : run.results.find(row => !row.success)?.message
    : parts.filter(part => part !== gain && part !== status).join(" · ");
  const position = (n: number) => (last ? n / last * 100 : 50) + "%";
  return <>
    <div className="replay-summary" ref={summaryRef} aria-live="polite">
      <div className="replay-caption"><History size={14} />执行回放 {i + 1} / {events.length}
        <span>{run.trigger === "云端" ? "云端" : "本地"} · {run.time.slice(5, 16)}</span>
        <button onClick={() => { play(false); onViewLog(run.id); }}>本次明细<ChevronRight size={13} /></button>
        {onOpenLogs && <button onClick={() => { play(false); onOpenLogs(); }}>全部日志<ChevronRight size={13} /></button>}
      </div>
      <b title={replayName(run)}>{replayName(run)}</b>
      <div className="replay-value" title={summary}>
        {gain ? <Gain key={run.id} active={active} text={gain.replace(/^(获得 |本次净增 )/, "+")} /> : <strong className={failed || pending ? "warn" : ""}>{status}</strong>}
        {detail && <span title={detail}>{detail}</span>}
      </div>
    </div>
    <div className="replay-links">
      <button onClick={back}><CalendarClock size={14} />返回计划</button>
      {task && <button onClick={() => { play(false); onLocate(run.task_id); }}>{task.problem && (failed || pending) ? "去处理" : "查看任务"}</button>}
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
        <input aria-label="拖动回放进度" aria-valuetext={replayName(run)} type="range" min={0} max={last} value={i}
          disabled={!last} onChange={e => move(+e.target.value)} />
        {events.map((event, j) => {
          const brand = siteBrand(event.checkin?.template_id ?? (event.results.length ? "zepp-step" : null));
          const verdict = runVerdict(event);
          return <button key={event.id} className="replay-point" aria-pressed={j === i}
            title={replayName(event) + " · " + event.time + " · " + verdict.summary}
            aria-label={replayName(event) + " · " + event.time.slice(5, 16) + " · " + verdict.status}
            style={{ left: position(j) }} onPointerDown={e => {
              if (e.button !== 0) return;
              e.currentTarget.parentElement?.setPointerCapture(e.pointerId);
              move(j);
            }} onClick={e => { if (!e.detail) move(j); }}>
            <span>{brand ? <SiteLogo brand={brand} size="xs" /> : replayName(event)[0]}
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
