/**
 * 玥玥动作素材的共用映射逻辑：状态 / 彩蛋 → 哪张精灵图、几帧、播多久。
 * 图片地址由调用方传入：正式应用用打包后的地址（petClips.ts），
 * 设计稿的单文件 HTML 用内联 data URL（design-prototype/task-flow/petClips.ts）。
 */
import { PET_CLIP_SECONDS, PET_EXTRA_CLIP, PET_STATE_CLIP, type PetClip, type PetGreeting, type PetIdleCue, type PetState } from "../api/agent.ts";

export type PetCue = PetIdleCue | PetGreeting | "guide";

export interface PetClipInfo extends PetClip {
  /** 换动作时用它重建帧层，动画从第一帧开始 */
  key: string;
  /** 图片地址 */
  src: string;
  /** 播一遍的时长，秒 */
  duration: number;
}

/** 业务状态加可选的彩蛋或招呼，决定此刻播哪组动作。彩蛋只在待机时出现，由状态机保证。 */
export function clipForSheets(sheets: Record<string, string>, state: PetState, cue?: PetCue | null): PetClipInfo {
  if (cue === "guide") return { sheet: "point-guide", frames: 10, loop: false, key: cue, src: sheets["point-guide"], duration: PET_CLIP_SECONDS["point-guide"] };
  const [key, clip] = cue ? [cue, PET_EXTRA_CLIP[cue]] : [state, PET_STATE_CLIP[state]];
  return { ...clip, key, src: sheets[clip.sheet], duration: PET_CLIP_SECONDS[clip.sheet] };
}
