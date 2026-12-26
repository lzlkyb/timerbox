import { useEffect, useRef, useState } from "react";
import Yue from "../agent/Yue";
import { PET_FLASH_MS } from "../agent/petState";
import { dispatch, getPet, quietMotion, usePet } from "../agent/petStore";
import { PET_VIDEO_SECONDS } from "../api/agent";

export type EditorPhase = "new" | "ready" | "listening" | "thinking" | "waitConfirm" | "executing";

// Yue 的 social 会覆盖全局动作。只有空闲时才借用预览头像，不占用全局业务状态。
function available(pet: ReturnType<typeof getPet>, now: number) {
  return !pet.panelOpen && !pet.holding.length && !pet.sleeping && !pet.reaction &&
    (!pet.flash || pet.flash.until <= now) && !quietMotion(now);
}

export function taskSaved() {
  const now = Date.now();
  if (available(getPet(), now)) dispatch({ type: "result", ok: true, now });
}

export default function EditorYue({ phase }: { phase: EditorPhase }) {
  const free = available(usePet(), Date.now());
  const [curious, setCurious] = useState(phase === "new");
  const [guidance, setGuidance] = useState<"thinking" | "guide" | "waitConfirm">("thinking");
  const encouraged = useRef(false);

  useEffect(() => {
    if (!free || phase !== "new") return setCurious(false);
    const timer = window.setTimeout(() => setCurious(false), PET_FLASH_MS.tilt);
    return () => window.clearTimeout(timer);
  }, [free, phase]);

  // 初始默认值不算填写。有效状态稳定后只指引一次，输入中断或业务抢占都不补播。
  useEffect(() => {
    if (!free && phase === "ready") encouraged.current = true;
    if (encouraged.current) {
      setGuidance("waitConfirm");
      return;
    }
    if (phase !== "ready") return;
    let timer = window.setTimeout(() => {
      encouraged.current = true;
      setGuidance("guide");
      timer = window.setTimeout(() => setGuidance("waitConfirm"), PET_VIDEO_SECONDS * 1000);
    }, 650);
    return () => window.clearTimeout(timer);
  }, [free, phase]);

  const action = phase === "new" ? (curious ? "tilt" : "waitConfirm")
    : phase === "ready" ? guidance : phase;
  return <Yue paused={false} portrait social={free ? action : undefined} />;
}
