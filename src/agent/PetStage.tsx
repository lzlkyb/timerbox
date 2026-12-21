import { useEffect, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import { type PetState } from "../api/agent";
import { clipFor, type PetCue } from "./petClips";
import { chromeHeight, clampPetSpot, defaultPetSpot, petBounds, petStageSize, snapPetSpot, viewportSize } from "./petLayout";
import "./pet.css";

/** 按下后移动超过这么多 px 才算拖动，否则当点击（开面板） */
const DRAG_THRESHOLD = 4;

type Spot = { x: number; y: number };

type DragState = {
  pointerId: number;
  startX: number;
  startY: number;
  originX: number;
  originY: number;
  moved: boolean;
};

export type PetStageProps = {
  state: PetState;
  /** 叠在待机上的彩蛋或招呼 */
  cue?: PetCue | null;
  /** 角色旁常驻的一行短状态语 */
  status: string;
  /** 需要用户注意时才出现的一句话；平时只有悬停或聚焦时的提示 */
  speech?: string | null;
  /** 不在计划页时（或计划页拖过之后）：走「右下角默认落点 / 已记坐标」的悬浮舞台 */
  floating?: boolean;
  /** 已被拖过的自定义位置（舞台左上角坐标）；null 表示还没拖过 */
  spot?: Spot | null;
  /** 拖完松手：把新位置（已夹紧、已吸附）交给外层记住 */
  onMove?: (spot: Spot) => void;
  onOpen: () => void;
  /** 鼠标或键盘靠近：打一次招呼 */
  onGreet: () => void;
};

/** 舞台尺寸取实际渲染的矩形（CSS 断点决定），拿不到时按窗口宽度推算 */
function stageSize(el: HTMLElement | null): { w: number; h: number } {
  const r = el?.getBoundingClientRect();
  if (r && r.width > 0 && r.height > 0) return { w: r.width, h: r.height };
  return petStageSize(typeof window === "undefined" ? 1280 : window.innerWidth);
}

/**
 * 首页角色舞台。舞台和人物容器的位置固定，切帧只改 `.pet-body-frame` 的 background-position；
 * 呼吸和影子各自一层，换动作不会把整个人挪一下。
 *
 * 位置两种来源：计划页默认走 `.schedule-pet-anchor` 的卡内插槽（is-anchored），
 * 其它页面或拖过的计划页用坐标定位（is-floating，left/top 落在舞台自身）。
 * 拖动只改舞台的 left/top，不碰人物容器与帧层，所以拖动过程中呼吸和换动作照常；
 * 按下的点如果没动过 4px，仍按点击处理（开面板）。
 */
export default function PetStage({
  state, cue = null, status, speech = null, floating = false, spot = null, onMove, onOpen, onGreet,
}: PetStageProps) {
  const clip = clipFor(state, cue);
  const stageRef = useRef<HTMLButtonElement>(null);
  const dragRef = useRef<DragState | null>(null);
  /** 刚拖完的那次 pointerup 会带出一个 click：吃掉它，别把拖动当点击开面板 */
  const suppressClickRef = useRef(false);
  /** 拖动期间挂在 window 上的监听清理函数；松手或卸载时调用 */
  const cleanupDragRef = useRef<(() => void) | null>(null);
  /** 拖动中的实时位置；松手后交给外层写进记忆（null = 没在拖） */
  const [live, setLive] = useState<Spot | null>(null);
  const [dragging, setDragging] = useState(false);
  /** 窗口尺寸变化时重算默认落点 / 夹紧已记位置（只影响本组件） */
  const [, setTick] = useState(0);
  const liveRef = useRef<Spot | null>(null);
  liveRef.current = live;
  const frame = {
    backgroundImage: 'url("' + clip.src + '")',
    // 循环动作按「帧数」走 jump-none：最后一帧也占一格，不会被 steps 跳过
    "--pet-frames": clip.frames,
    "--pet-duration": clip.duration + "s",
  } as CSSProperties;

  const isFloating = floating || live !== null;
  const pos: Spot | null = live ?? (isFloating ? resolveSpot(spot, stageSize(stageRef.current)) : null);
  const style = pos ? ({ left: pos.x + "px", top: pos.y + "px" } as CSSProperties) : undefined;

  useEffect(() => {
    if (!floating) return;
    const onResize = () => {
      if (!dragRef.current) setTick((value) => value + 1);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [floating]);

  // 组件卸载时把还挂着的拖动监听摘掉（正常松手时已经摘过，这里是兜底）
  useEffect(() => () => cleanupDragRef.current?.(), []);

  function boundsFor() {
    return petBounds(viewportSize(), chromeHeight(), stageSize(stageRef.current));
  }

  function onPointerDown(event: ReactPointerEvent<HTMLButtonElement>) {
    if (event.button !== 0) return;
    const el = stageRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    // 卡内锚定时矩形就是它此刻在屏幕上的位置：从这里起拖，视觉上不会跳一下
    const origin = isFloating
      ? (pos ?? liveRef.current ?? { x: Math.round(rect.left), y: Math.round(rect.top) })
      : { x: Math.round(rect.left), y: Math.round(rect.top) };
    const drag: DragState = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originX: origin.x,
      originY: origin.y,
      moved: false,
    };
    dragRef.current = drag;
    setDragging(true);

    // 监听当场挂上：不依赖重渲染后的 effect，同一帧里的移动 / 松手都不会漏
    // （测试里 pointerdown → pointermove → pointerup 连续派发也能走通）
    const move = (e: PointerEvent) => {
      if (dragRef.current !== drag || e.pointerId !== drag.pointerId) return;
      const dx = e.clientX - drag.startX;
      const dy = e.clientY - drag.startY;
      if (!drag.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
      drag.moved = true;
      setLive(clampPetSpot({ x: drag.originX + dx, y: drag.originY + dy }, boundsFor()));
    };
    const finish = (e: PointerEvent, commit: boolean) => {
      cleanup();
      if (dragRef.current !== drag) return;
      dragRef.current = null;
      setDragging(false);
      if (!drag.moved) {
        setLive(null);
        return;
      }
      // 拖动结束产生的 click 一律吞掉
      suppressClickRef.current = true;
      window.setTimeout(() => { suppressClickRef.current = false; }, 0);
      if (!commit) {
        setLive(null);
        return;
      }
      const dx = e.clientX - drag.startX;
      const dy = e.clientY - drag.startY;
      const snapped = snapPetSpot({ x: drag.originX + dx, y: drag.originY + dy }, boundsFor());
      setLive(null);
      onMove?.(snapped);
    };
    const up = (e: PointerEvent) => finish(e, true);
    const cancel = (e: PointerEvent) => finish(e, false);
    const cleanup = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      if (cleanupDragRef.current === cleanup) cleanupDragRef.current = null;
    };
    cleanupDragRef.current = cleanup;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
  }

  return <button
    ref={stageRef}
    type="button"
    className={"pet-stage " + (isFloating ? "is-floating" : "is-anchored") + (dragging ? " is-dragging" : "")}
    data-state={state}
    data-clip={clip.key}
    style={style}
    aria-label={"和盒仔玥玥聊天。" + status}
    title={isFloating ? "点我和盒仔玥玥聊天，按住可以拖动换位置" : undefined}
    onClick={(event) => {
      if (suppressClickRef.current) {
        suppressClickRef.current = false;
        event.preventDefault();
        return;
      }
      onOpen();
    }}
    onMouseEnter={onGreet}
    onFocus={onGreet}
    onPointerDown={onPointerDown}
  >
    <span className="pet-status" role="status"><i aria-hidden="true"/>{status}</span>
    <span className="pet-character" aria-hidden="true">
      <span className="pet-shadow"/>
      <span className="pet-breathe">
        <span key={clip.key} className={"pet-body-frame pet-clip-" + (clip.loop ? "loop" : "once")} style={frame}/>
      </span>
    </span>
    <span className={"pet-speech" + (speech ? " is-on" : "")}>{speech ?? "点我聊天"}</span>
  </button>;
}

/** 位置：有记忆用记忆（夹进当前可用区），没有就用右下角默认点 */
function resolveSpot(spot: Spot | null, size: { w: number; h: number }): Spot {
  const chrome = chromeHeight();
  if (spot) return clampPetSpot(spot, petBounds(viewportSize(), chrome, size));
  return defaultPetSpot(viewportSize(), chrome);
}
