import { useState, useEffect } from "react";
import {
  ChevronRight,
  ChevronLeft,
  History,
  Play,
  Pause,
  ArrowUpRight,
  CalendarClock,
  Check,
  AlertCircle,
} from "lucide-react";
import SiteLogo from "../../src/brand/SiteLogo";
import { backend } from "review-fixtures";
import { runSummary } from "../../src/执行明细";
import { taskKey } from "../../src/planState";
import "./day.css";

export function Replay({ rows, onLocate, back }) {
  const events = backend.logs
    .slice(0, 6)
    .reverse()
    .map((r) => ({ ...r, row: rows.find((t) => t.key === taskKey(null, r.task_id)) }));
  const [i, choose] = useState(() =>
      Math.max(
        0,
        events.findIndex((e) => e.task_id === "w1"),
      ),
    ),
    [playing, play] = useState(false);
  const r = events[i] ?? events.at(-1),
    reward = r.checkin?.balance?.reward,
    credits = r.checkin?.balance?.credits;
  useEffect(() => {
    if (!playing) return;
    const tick = setTimeout(() => (i >= events.length - 1 ? play(false) : choose(i + 1)), 1850);
    return () => clearTimeout(tick);
  }, [playing, i, events.length]);
  function move(to) {
    play(false);
    choose(Math.max(0, Math.min(events.length - 1, to)));
  }
  const [main, sub] = r.failed
    ? [r.checkin?.outcome.reason ?? "执行未完成", "需要重新授权"]
    : reward
      ? [
          "+" + reward.amount + " " + reward.unit,
          credits ? "剩余 " + credits.remaining.toLocaleString("zh-CN") + " 积分" : "已签到",
        ]
      : r.results.length
        ? [
            "+" + (r.results[0].step - r.results[0].reading.before).toLocaleString("zh-CN") + " 步",
            "当日 " + r.results[0].step.toLocaleString("zh-CN") + " 步",
          ]
        : ["签到成功", "奖励额度未知"];
  const tone = r.failed ? "#a24c5c" : reward?.unit === "魔粒" ? "#735abd" : r.results.length ? "#b35b37" : "#366c8f";
  return (
    <section className="day-replay" aria-label="执行回放" style={{ "--tone": tone }}>
      <svg className="day-hills" viewBox="0 0 800 250" preserveAspectRatio="none" aria-hidden="true">
        <defs>
          <linearGradient id="veil">
            <stop stopColor="#10192f" />
            <stop offset="1" stopColor="#141e3b" stopOpacity="0" />
          </linearGradient>
          <linearGradient id="mist" x2="0" y2="1">
            <stop stopColor="#ffd59e" />
            <stop offset="1" stopColor="#dda2a4" stopOpacity="0" />
          </linearGradient>
        </defs>
        {Array.from({ length: 64 }, (_, j) => (
          <circle
            key={j}
            cx={260 + ((j * 137) % 540)}
            cy={(j * j * 79) % 156}
            r={j % 7 ? 0.8 : 1.65}
            fill="#fff2cd"
            opacity={0.28 + (j % 5) * 0.13}
          />
        ))}
        {[0, 1, 2].map((n) => (
          <path
            key={n}
            d={"M250 " + (160 + n * 6) + " Q620 " + (-43 + n * 12) + " 860 " + (44 + n * 7)}
            fill="none"
            stroke="#ffdfa4"
            strokeOpacity={0.25 - n * 0.06}
          />
        ))}
        <path
          fill="url(#mist)"
          d="M180 173L342 123 374 133 445 101 482 114 506 108 534 123 641 75 685 98 727 86 798 50 817 75V250H180Z"
        />
        <path fill="#79658c" d="M202 194L450 120 508 144 575 95 617 115 676 93 741 119 800 86V250H0Z" />
        <path fill="#434366" d="M0 135L339 193 435 142 517 168 594 123 642 135 730 100 765 110 800 97V250H0Z" />
        <path fill="#232d50" d="M0 143Q185 87 365 163T804 122V250H0Z" />
        <rect width="800" height="250" fill="url(#veil)" />
        {[317, 431, 496, 730, 667].map((x, j) => (
          <path
            key={j}
            transform={"translate(" + x + " " + [34, 59, 19, 82, 43][j] + ")"}
            fill="#ffe2ae"
            d="M0 -6Q.4 -.5 4 0Q.4 .5 0 6Q-.4 .5 -4 0Q-.4 -.5 0 -6"
          />
        ))}
      </svg>
      <div className="day-head">
        <span>
          <History size={15} />
          执行回放 <i /> 最近 {events.length} 次
        </span>
        <button onClick={back}>
          <CalendarClock size={14} />
          返回计划
        </button>
      </div>
      <div className="day-now-result" key={r.id} aria-live="polite">
        <div>
          {r.failed ? <AlertCircle size={15} /> : <Check size={16} />}
          {r.task_name}{" "}
          <span>
            {r.trigger === "云端" ? "云端" : "本地"} · {r.time.slice(5, 16)}
          </span>
        </div>
        <strong>{main}</strong>
        <b>{sub}</b>
        <button
          className="day-locate"
          onClick={() => {
            play(false);
            onLocate(r.row.key);
          }}
        >
          查看任务
          <ArrowUpRight size={14} />
        </button>
      </div>
      <div className="day-scrub">
        <button
          className="day-play"
          aria-label={playing ? "暂停回放" : "播放回放"}
          onClick={() => {
            if (!playing && i >= events.length - 2) choose(0);
            play(!playing);
          }}
        >
          {playing ? <Pause size={16} /> : <Play size={16} />}
        </button>
        <div className="day-reel" style={{ "--progress": (100 * i) / (events.length - 1) + "%" }}>
          <div className="day-track">
            <div />
          </div>
          {events.map((e, j) => (
            <button
              key={e.id}
              className="day-point"
              title={e.task_name + " · " + runSummary(e)}
              aria-label={e.task_name}
              aria-pressed={j === i}
              onClick={() => move(j)}
              style={{ left: (j * 100) / (events.length - 1) + "%" }}
            >
              <span>
                {e.row?.brand ? <SiteLogo brand={e.row.brand} size="xs" /> : e.task_name[0]}
                <i data-error={!!e.failed} />
              </span>
              <time>{e.time.slice(11, 16)}</time>
            </button>
          ))}
          <input
            aria-label="拖动回放进度"
            type="range"
            min={0}
            max={events.length - 1}
            step={1}
            value={i}
            onChange={(e) => move(+e.target.value)}
          />
        </div>
        <div className="day-arrows">
          <button aria-label="上一条" disabled={!i} onClick={() => move(i - 1)}>
            <ChevronLeft size={16} />
          </button>
          <button aria-label="下一条" disabled={i === events.length - 1} onClick={() => move(i + 1)}>
            <ChevronRight size={16} />
          </button>
        </div>
      </div>
    </section>
  );
}
