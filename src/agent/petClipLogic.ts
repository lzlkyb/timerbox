/** 生产客户端和单文件设计稿共用同一份动作映射。 */
import { PET_VIDEO_SECONDS, PET_EXTRA_CLIP, PET_STATE_CLIP, type PetClip, type PetGreeting, type PetIdleCue, type PetState } from "../api/agent.ts";

export type PetCue = PetIdleCue | PetGreeting | "guide";

export interface PetClipInfo extends PetClip {
  /** 换动作时用它重建帧层，动画从第一帧开始 */
  key: string;
  /** 视频地址 */
  src: string;
  /** 播一遍的时长，秒 */
  duration: number;
}

/** 业务状态加可选的彩蛋或招呼，决定此刻播哪组动作。彩蛋只在待机时出现，由状态机保证。 */
export function clipForSheets(sheets: Record<string, string>, state: PetState, cue?: PetCue | null): PetClipInfo {
  if (cue === "guide") return { sheet: "point-guide", loop: false, key: cue, src: sheets["point-guide"], duration: PET_VIDEO_SECONDS };
  const [key, clip] = cue ? [cue, PET_EXTRA_CLIP[cue]] : [state, PET_STATE_CLIP[state]];
  return { ...clip, key, src: sheets[clip.sheet], duration: PET_VIDEO_SECONDS };
}
