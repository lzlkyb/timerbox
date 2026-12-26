import { useEffect, useRef, useState } from "react";
import type { UpdateState } from "../api";
import { STALL_MS, etaLabel, humanSize, humanSpeed } from "./progress";

interface Props {
  state: UpdateState;
  percent: number | null;
  /** 字节/秒；0 表示还没开始或已停止上报 */
  speed: number;
  /** 已切到第几个源（1 = 没切过） */
  sourceIndex: number;
}

/**
 * 下载进度条与读数。
 *
 * 读数要比「47%」多回答一个问题：**还要多久**。总量已知、速度有效时给剩余时间；
 * 两个前提缺一个就不显示 —— 宁可不写，也别写一个会跳来跳去的假数字。
 *
 * 「等待响应」是这里最容易被漏掉的一档：多源竞速时某条连接可能已经死了，但速度
 * 读数还冻在最后一个值上。没有这一档，用户看到的是「1.2 MB/s 但进度不动」，
 * 只能靠猜。心跳断了就明说。
 */
export default function UpdateProgress({ state, percent, speed, sourceIndex }: Props) {
  const active = state.phase === "downloading";
  const [stalled, setStalled] = useState(false);
  // 最后一次收到进度的时刻。用 downloaded 变化当心跳源：后端 250ms 推一次，
  // 真卡死时它就不再变了。
  const beat = useRef(0);

  useEffect(() => {
    if (!active) return;
    beat.current = Date.now();
    setStalled(false);
  }, [active, state.downloaded]);

  useEffect(() => {
    if (!active) {
      setStalled(false);
      return;
    }
    const timer = window.setInterval(() => {
      setStalled(Date.now() - beat.current > STALL_MS);
    }, 400);
    return () => window.clearInterval(timer);
  }, [active]);

  if (!active && state.phase !== "verifying") return null;

  // 字节收齐但还没进 staged：正在验签 + 落盘。minisign 要读完整包，大包会有
  // 一两秒。这段不显示出来的话，界面就是「100% 停在那里」。
  const verifying = state.phase === "verifying" || (state.total > 0 && state.downloaded >= state.total);

  const speedLabel = humanSpeed(speed);
  const eta = etaLabel(state.total, state.downloaded, speed);

  return (
    <div className="update-progress">
      <div className="update-track">
        <div
          className={`update-bar ${percent === null ? "indeterminate" : ""}`}
          style={percent === null ? undefined : { transform: `scaleX(${percent / 100})` }}
          role="progressbar"
          aria-label={verifying ? "正在校验安装包" : "下载进度"}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent ?? undefined}
        />
      </div>
      <span className="update-size">
        {/* 收齐之后不再有进度事件，此时的「静默」是正常的，不能判成卡死 */}
        {verifying ? (
          <>
            {state.total > 0 && humanSize(state.total) + " · "}正在校验安装包…
          </>
        ) : (
          <>
            {percent === null ? humanSize(state.downloaded) : `${percent}% · ${humanSize(state.downloaded)} / ${humanSize(state.total)}`}
            {/* 卡住时速度是旧值，显示它等于骗人；换成一句状态说明 */}
            {stalled ? " · 等待响应…" : speedLabel && ` · ${speedLabel}`}
            {!stalled && eta && ` · ${eta}`}
            {sourceIndex > 1 && ` · 已切换到第 ${sourceIndex} 个源`}
          </>
        )}
      </span>
    </div>
  );
}
