import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import { type PetState } from "../api/agent";
import { clipFor, PET_VIDEOS, type PetCue } from "./petClips";
import PetVideo from "./PetVideo";
import { StrideContext, usePetRoam } from "./petRoam";
import { usePetSpace } from "./petSpace";
import { REACTION_TEXT, type PetReaction } from "./companionInteraction";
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
  stageRef?: React.RefObject<HTMLButtonElement | null>;
  view?: string;
  scale?: number;
  paused?: boolean;
  /** 反馈前尝试向内容靠近一小步，不修改手动落点。 */
  approach?: boolean;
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

/**
 * 首页角色舞台。舞台和人物容器的位置固定，状态视频在 `.pet-body-frame` 内双缓冲交叉淡化；
 * 呼吸已在素材帧内，外层不再整身浮动；换动作不会移动舞台。
 *
 * 位置两种来源：计划页默认走 `.schedule-pet-anchor` 的卡内插槽（is-anchored），
 * 其它页面或拖过的计划页用坐标定位（is-floating，left/top 落在舞台自身）。
 * 拖动只改舞台的 left/top，不碰人物容器与帧层，所以拖动过程中呼吸和换动作照常；
 * 按下的点如果没动过 4px，仍按点击处理（开面板）。
 */
export default function PetStage({
  children, stageRef: externalRef, scale = 1, view = "plan", paused = false, approach = false, state, cue = null, reaction = null, status, speech = null, floating = false, spot = null, onMove, onOpen, onGreet, onAway,
}: PetStageProps) {
  const clip = clipFor(state, cue);
  const localRef = useRef<HTMLButtonElement>(null);
  const stageRef = externalRef ?? localRef;
  const dragRef = useRef<DragState | null>(null);
  /** 刚拖完的那次 pointerup 会带出一个 click：吃掉它，别把拖动当点击开面板 */
  const suppressClickRef = useRef(false);
  /** 拖动期间挂在 window 上的监听清理函数；松手或卸载时调用 */
  const cleanupDragRef = useRef<(() => void) | null>(null);
  const patTimerRef = useRef<number | undefined>(undefined);
  /** 拖动中的实时位置；松手后交给外层写进记忆（null = 没在拖） */
  const [live, setLive] = useState<Spot | null>(null);
  const [dragging, setDragging] = useState(false);
  const [, setTick] = useState(0);
  const [blocked, setBlocked] = useState(false);
  const place = usePetSpace(stageRef, view, floating && view !== "plan", scale, spot);
  const size = (!live && place) || petStageSize(viewportSize().w, scale);
  const custom = blocked ? null : spot;
  const isFloating = live !== null || (floating && !(blocked && view === "plan"));
  const stride = usePetRoam(stageRef, view, cue, paused, dragging, state === "idle" && !cue && !reaction, place, approach);
  const pos = live ?? place ?? (isFloating ? resolveSpot(custom, size) : null);
  const style = pos ? ({ left: pos.x, top: pos.y, width: size.w, height: size.h,
    "--floating-pet-size": (!live && place ? place.figure : size.h) + "px" } as CSSProperties) : undefined;

  useLayoutEffect(() => {
    // 切页只淡入，不沿两页落点连线穿过表单，也不改变漫步用的 transform。
    const stage = stageRef.current;
    if (!stage || view === "plan" || stage.querySelector('[data-still="true"]')) return;
    const fade = stage.animate?.([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: "ease-out" });
    return () => fade?.cancel();
  }, [view]);

  useLayoutEffect(() => {
    if (!floating || view !== "plan") { setBlocked(false); return; }
    const shell = stageRef.current?.closest(".shell-main");
    const workspace = shell?.querySelector(":scope > .workspace");
    const content = workspace?.querySelector("#view-plan .list-section");
    // 用记忆坐标判断遮挡，临时回到山谷或停靠区时不改写用户的位置。
    const check = () => {
      if (!spot || !content) { setBlocked(false); return; }
      const area = content.getBoundingClientRect();
      const target = petStageSize(viewportSize().w, scale);
      const { x, y } = resolveSpot(spot, target);
      setBlocked(area.width > 0 && y < area.bottom + 8 && x < area.right + 8 && x + target.w > area.left - 8);
    };
    const onResize = () => {
      if (!dragRef.current) setTick((value) => value + 1);
      check();
    };
    check();
    window.addEventListener("resize", onResize);
    if (spot) shell?.addEventListener("scroll", check);
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(onResize);
    const sidebar = document.querySelector(".app-sidebar");
    if (sidebar) observer?.observe(sidebar);
    if (spot && content) observer?.observe(content);
    if (spot && workspace && content !== workspace) observer?.observe(workspace);
    return () => {
      window.removeEventListener("resize", onResize);
      shell?.removeEventListener("scroll", check);
      observer?.disconnect();
    };
  }, [floating, spot, view, scale]);

  // 组件卸载时把还挂着的拖动监听摘掉（正常松手时已经摘过，这里是兜底）
  useEffect(() => () => { cleanupDragRef.current?.(); window.clearTimeout(patTimerRef.current); }, []);

  function boundsFor() {
    const viewport = viewportSize();
    return petBounds(viewport, chromeHeight(), petStageSize(viewport.w, scale));
  }

  function onPointerDown(event: ReactPointerEvent<HTMLButtonElement>) {
    if (event.button !== 0 || dragRef.current) return;
    const el = stageRef.current;
    if (!el) return;
    suppressClickRef.current = false;
    onAway?.();
    const rect = el.getBoundingClientRect();
    // 卡内角色切到更大的悬浮舞台时，让人物中心仍在原处，不让它从指针下跳走。
    const character = el.querySelector(".pet-character")?.getBoundingClientRect();
    const dragSize = petStageSize(window.innerWidth, scale);
    const floatingSize = dragSize.h;
    let origin = !rect.width && pos ? pos : { x: rect.left, y: rect.top };
    if (character?.width) {
      origin = {
        x: character.left + character.width / 2 - dragSize.w + floatingSize / 2,
        y: character.top + character.height / 2 - dragSize.h + floatingSize / 2,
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
      if (e.pointerId !== drag.pointerId) return;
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
    const blur = () => finish(event.nativeEvent, false);
    const cleanup = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("blur", blur);
      if (cleanupDragRef.current === cleanup) cleanupDragRef.current = null;
    };
    cleanupDragRef.current = cleanup;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("blur", blur);
  }

  return <button
    ref={stageRef}
    type="button"
    className={"pet-stage " + (isFloating ? "is-floating" : "is-anchored") + (dragging ? " is-dragging" : "")}
    data-state={state}
    data-docked={isFloating && !live && (place ? !place.manual : !custom) || undefined}
    data-no-space={!live && place === null || undefined}
    data-compact={!live && place && place.w <= place.figure ? (place.h > place.figure ? "above" : "alone") : undefined}
    data-rail={!live && place && place.w < place.figure || undefined}
    data-clip={clip.key}
    data-reaction={reaction ?? undefined}
    style={style}
    aria-label={"和盒仔玥玥聊天。" + status + (speech ? "。" + speech : "")}
    title={speech ?? "点我聊天，停留时我会看向你；按住拖动可以换位置"}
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
        <StrideContext.Provider value={stride}>
          {children ?? <span className="pet-body-frame"><PetVideo src={stride ? PET_VIDEOS[stride] : clip.src}
            loop={stride === "turn" ? false : clip.loop} clipKey={stride ?? clip.key} still={paused} /></span>}
        </StrideContext.Provider>
      </span>
    </span>
    <span className={"pet-speech" + (speech || reaction ? " is-on" : "")}><span>{dragging ? "轻轻放下我呀" : speech ?? (reaction ? REACTION_TEXT[reaction] : "点我聊天 · 按住可拖动")}</span></span>
  </button>;
}

/** 位置：有记忆用记忆（夹进当前可用区），没有就用右下角默认点 */
function resolveSpot(spot: Spot | null, size: { w: number; h: number }): Spot {
  const chrome = chromeHeight();
  if (spot) return clampPetSpot(spot, petBounds(viewportSize(), chrome, size));
  return defaultPetSpot(viewportSize(), chrome, size);
}
