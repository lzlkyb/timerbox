import { useEffect, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import { type PetState } from "../api/agent";
import { clipFor, type PetCue } from "./petClips";
import type { PetReaction } from "./companionInteraction";
import { dispatch as petEvent } from "./petStore";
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
  children?: React.ReactNode;
  state: PetState;
  /** 叠在待机上的彩蛋或招呼 */
  cue?: PetCue | null;
  reaction?: PetReaction | null;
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
  onAway?: () => void;
};

/** 舞台尺寸取实际渲染的矩形（CSS 断点决定），拿不到时按窗口宽度推算 */
function stageSize(el: HTMLElement | null): { w: number; h: number } {
  const r = el?.getBoundingClientRect();
  if (r && r.width > 0 && r.height > 0) return { w: r.width, h: r.height };
  return petStageSize(typeof window === "undefined" ? 1280 : window.innerWidth);
}

/**
 * 首页角色舞台。舞台和人物容器的位置固定，切帧只改 `.pet-body-frame` 的 background-position；
 * 呼吸已在素材帧内，外层不再整身浮动；换动作不会移动舞台。
 *
 * 位置两种来源：计划页默认走 `.schedule-pet-anchor` 的卡内插槽（is-anchored），
 * 其它页面或拖过的计划页用坐标定位（is-floating，left/top 落在舞台自身）。
 * 拖动只改舞台的 left/top，不碰人物容器与帧层，所以拖动过程中呼吸和换动作照常；
 * 按下的点如果没动过 4px，仍按点击处理（开面板）。
 */
export default function PetStage({
  children, state, cue = null, reaction = null, status, speech = null, floating = false, spot = null, onMove, onOpen, onGreet, onAway,
}: PetStageProps) {
  const clip = clipFor(state, cue);
  const stageRef = useRef<HTMLButtonElement>(null);
  const dragRef = useRef<DragState | null>(null);
  /** 刚拖完的那次 pointerup 会带出一个 click：吃掉它，别把拖动当点击开面板 */
  const suppressClickRef = useRef(false);
  /** 拖动期间挂在 window 上的监听清理函数；松手或卸载时调用 */
  const cleanupDragRef = useRef<(() => void) | null>(null);
  const patTimerRef = useRef<number | undefined>(undefined);
  const outgoingTimerRef = useRef<number | undefined>(undefined);
  const previousClipRef = useRef(clip);
  const [outgoingClip, setOutgoingClip] = useState<typeof clip | null>(null);
  /** 拖动中的实时位置；松手后交给外层写进记忆（null = 没在拖） */
  const [live, setLive] = useState<Spot | null>(null);
  const [dragging, setDragging] = useState(false);
  /** 窗口尺寸变化时重算默认落点 / 夹紧已记位置（只影响本组件） */
  const [, setTick] = useState(0);
  const frame = {
    animationName: clip.key === "idle" ? "pet-idle" : undefined, animationTimingFunction: clip.key === "idle" ? "steps(1, end)" : undefined,
    backgroundImage: 'url("' + clip.src + '")',
    // 循环动作按「帧数」走 jump-none：最后一帧也占一格，不会被 steps 跳过
    "--pet-frames": clip.frames,
    "--pet-duration": clip.duration + "s",
  } as CSSProperties;
  const outgoingFrame = outgoingClip ? ({
    backgroundImage: 'url("' + outgoingClip.src + '")',
    "--pet-frames": outgoingClip.frames,
    "--pet-duration": outgoingClip.duration + "s",
  } as CSSProperties) : undefined;

  // Keep the previous sheet under the new one briefly so state changes do not look like a slide cut.
  useEffect(() => {
    if (children || previousClipRef.current.key === clip.key) return;
    setOutgoingClip(previousClipRef.current);
    previousClipRef.current = clip;
    window.clearTimeout(outgoingTimerRef.current);
    outgoingTimerRef.current = window.setTimeout(() => setOutgoingClip(null), 180);
    return () => window.clearTimeout(outgoingTimerRef.current);
  }, [clip.key]);

  const isFloating = floating || live !== null;
  const pos: Spot | null = live ?? (isFloating ? resolveSpot(spot, stageSize(stageRef.current)) : null);
  const style = pos ? ({ left: pos.x + "px", top: pos.y + "px" } as CSSProperties) : undefined;

  useEffect(() => {
    if (!floating) return;
    const onResize = () => {
      if (!dragRef.current) setTick((value) => value + 1);
    };
    window.addEventListener("resize", onResize);
    const sidebar = document.querySelector(".app-sidebar");
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(onResize);
    if (sidebar) observer?.observe(sidebar);
    return () => {
      window.removeEventListener("resize", onResize);
      observer?.disconnect();
    };
  }, [floating]);

  // 组件卸载时把还挂着的拖动监听摘掉（正常松手时已经摘过，这里是兜底）
  useEffect(() => () => cleanupDragRef.current?.(), []);

  function boundsFor() {
    const viewport = viewportSize();
    return petBounds(viewport, chromeHeight(), petStageSize(viewport.w));
  }

  function onPointerDown(event: ReactPointerEvent<HTMLButtonElement>) {
    if (event.button !== 0) return;
    const el = stageRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    // 卡内角色切到更大的悬浮舞台时，让人物中心仍在原处，不让它从指针下跳走。
    const character = el.querySelector(".pet-character")?.getBoundingClientRect();
    const size = petStageSize(window.innerWidth);
    const floatingSize = parseFloat(getComputedStyle(el).getPropertyValue("--floating-pet-size"));
    let origin = !rect.width && pos ? pos : { x: rect.left, y: rect.top };
    if (character?.width && floatingSize) {
      origin = {
        x: character.left + character.width / 2 - size.w + floatingSize / 2,
        y: character.top + character.height / 2 - size.h + floatingSize / 2,
      };
    }
    const drag: DragState = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originX: origin.x,
      originY: origin.y,
      moved: false,
    };
    dragRef.current = drag;
    window.clearTimeout(patTimerRef.current);
    patTimerRef.current = window.setTimeout(() => {
      if (dragRef.current !== drag || drag.moved) return;
      suppressClickRef.current = true;
      petEvent({ type: "reaction", kind: "pat", now: Date.now() });
    }, 450);


    // 监听当场挂上：不依赖重渲染后的 effect，同一帧里的移动 / 松手都不会漏
    // （测试里 pointerdown → pointermove → pointerup 连续派发也能走通）
    const move = (e: PointerEvent) => {
      if (dragRef.current !== drag || e.pointerId !== drag.pointerId) return;
      const dx = e.clientX - drag.startX;
      const dy = e.clientY - drag.startY;
      if (!drag.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
      window.clearTimeout(patTimerRef.current);
      if (!drag.moved) { onAway?.(); setDragging(true); }
      drag.moved = true;
      setLive(clampPetSpot({ x: drag.originX + dx, y: drag.originY + dy }, boundsFor()));
    };
    const finish = (e: PointerEvent, commit: boolean) => {
      cleanup();
      window.clearTimeout(patTimerRef.current);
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
      petEvent({ type: "reaction", kind: "land", now: Date.now() });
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
    data-docked={floating && !spot && !live || undefined}
    data-clip={clip.key}
    data-reaction={reaction ?? undefined}
    style={style}
    aria-label={"和盒仔玥玥聊天。" + status}
    title="点我聊天，停留时我会看向你；按住拖动可以换位置"
    onClick={(event) => {
      if (suppressClickRef.current) {
        suppressClickRef.current = false;
        event.preventDefault();
        return;
      }
      onAway?.();
      onOpen();
    }}
    onMouseEnter={() => onGreet()}
    onMouseLeave={onAway}
    onBlur={onAway}
    onFocus={() => onGreet()}
    onPointerDown={onPointerDown}
  >
    <span className="pet-status" role="status"><i aria-hidden="true"/>{status}</span>
    <span className="pet-character" aria-hidden="true">
      <span className="pet-shadow"/>
      <span className="pet-breathe">
        {children ?? <>{outgoingClip && <span className={"pet-body-frame pet-clip-" + (outgoingClip.loop ? "loop" : "once") + " is-exiting"} style={outgoingFrame}/>}
        <span key={clip.key} className={"pet-body-frame pet-clip-" + (clip.loop ? "loop" : "once")} style={frame}/></>}
      </span>
    </span>
    <span className={"pet-speech" + (speech || reaction ? " is-on" : "")}>{dragging ? "轻轻放下我呀" : speech ?? (reaction ? ({ tilt: "在看你呢", nod: "嗯嗯，我在听", pat: "嘿嘿，摸摸头好舒服", thanks: "收到你的夸夸啦", night: "晚安呀，想聊时再叫我", guide: "看看这张计划，确认后我才会动手", reassure: "我还在处理，进度会留在对话里", land: "站稳啦，就在这里陪你" } as Record<PetReaction, string>)[reaction] : "点我聊天 · 按住可拖动")}</span>
  </button>;
}

/** 位置：有记忆用记忆（夹进当前可用区），没有就用右下角默认点 */
function resolveSpot(spot: Spot | null, size: { w: number; h: number }): Spot {
  const chrome = chromeHeight();
  if (spot) return clampPetSpot(spot, petBounds(viewportSize(), chrome, size));
  return defaultPetSpot(viewportSize(), chrome);
}
