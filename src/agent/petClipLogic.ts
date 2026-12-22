/**
 * 玥玥动作素材的共用映射逻辑：状态 / 彩蛋 → 哪张精灵图、几帧、播多久。
 * 图片地址由调用方传入：正式应用用打包后的地址（petClips.ts），
 * 设计稿的单文件 HTML 用内联 data URL（design-prototype/task-flow/petClips.ts）。
 */
import { PET_EXTRA_CLIP, PET_STATE_CLIP, type PetClip, type PetGreeting, type PetIdleCue, type PetState } from "../api/agent";

export type PetCue = PetIdleCue | PetGreeting | "guide";

/** 每组动作播一遍的时长（秒）。循环动作也是这个节奏。 */
const DURATION: Record<string, number> = {
  "idle-loop": 1.8, "walk-loop": 1.15, "greet-wave": 1.1, "bye-wave": 1.1, listen: 1.5, "think-read": 1.8, "point-guide": 1.5,
  "wait-confirm": 2.2, celebrate: 1.3, concerned: 1.6, sleep: 2.6, stretch: 1.3, "sit-toy": 2.4, "roll-play": 1.9, "hand-suck": 1.4,
  "talk-loop": 1.2, "working-loop": 1.5, "notice-card": 1.5,
};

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
  if (cue === "guide") return { sheet: "point-guide", frames: 6, loop: false, key: cue, src: sheets["point-guide"], duration: DURATION["point-guide"] };
  const [key, clip] = cue ? [cue, PET_EXTRA_CLIP[cue]] : [state, PET_STATE_CLIP[state]];
  return { ...clip, key, src: sheets[clip.sheet], duration: DURATION[clip.sheet] };
}
