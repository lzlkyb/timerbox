/**
 * 玥玥的动作素材，按名字取。首页舞台、会话面板和计划卡都从这里拿同一份，
 * 换素材只改这里。每张图都是 256×256 的横排精灵图：站立身高 228px，脚底在 y=241，
 * 头的大小在各张之间一致，所以状态切换时人物不缩放也不跳位。
 */
import { PET_EXTRA_CLIP, PET_STATE_CLIP, type PetClip, type PetGreeting, type PetIdleCue, type PetState } from '../../src/api/agent';
import avatar from './pet-assets/avatar.png?inline';
import idleLoop from './pet-assets/idle-loop.png?inline';
import walkLoop from './pet-assets/walk-loop.png?inline';
import greetWave from './pet-assets/greet-wave.png?inline';
import byeWave from './pet-assets/bye-wave.png?inline';
import listen from './pet-assets/listen.png?inline';
import thinkRead from './pet-assets/think-read.png?inline';
import pointGuide from './pet-assets/point-guide.png?inline';
import waitConfirm from './pet-assets/wait-confirm.png?inline';
import celebrate from './pet-assets/celebrate.png?inline';
import concerned from './pet-assets/concerned.png?inline';
import sleep from './pet-assets/sleep.png?inline';
import stretch from './pet-assets/stretch.png?inline';
import sitToy from './pet-assets/sit-toy.png?inline';
import rollPlay from './pet-assets/roll-play.png?inline';
import handSuck from './pet-assets/hand-suck.png?inline';

export type PetCue = PetIdleCue | PetGreeting;

/** 聊天头像：裁自待机循环首帧，和首页人物同一套素材。 */
export const petAvatar = avatar;

export const PET_SHEETS: Record<string, string> = {
  'idle-loop': idleLoop, 'walk-loop': walkLoop, 'greet-wave': greetWave, 'bye-wave': byeWave, listen, 'think-read': thinkRead,
  'point-guide': pointGuide, 'wait-confirm': waitConfirm, celebrate, concerned, sleep, stretch, 'sit-toy': sitToy,
  'roll-play': rollPlay, 'hand-suck': handSuck,
};

/** 每组动作播一遍的时长（秒）。循环动作也是这个节奏。 */
const DURATION: Record<string, number> = {
  'idle-loop': 1.8, 'walk-loop': 1.15, 'greet-wave': 1.1, 'bye-wave': 1.1, listen: 1.5, 'think-read': 1.8, 'point-guide': 1.5,
  'wait-confirm': 2.2, celebrate: 1.3, concerned: 1.6, sleep: 2.6, stretch: 1.3, 'sit-toy': 2.4, 'roll-play': 1.9, 'hand-suck': 1.4,
};

export interface PetClipInfo extends PetClip {
  /** 换动作时用它重建帧层，动画从第一帧开始 */
  key: string;
  /** 图片地址（内联的 data URL） */
  src: string;
  /** 播一遍的时长，秒 */
  duration: number;
}

/** 业务状态加可选的彩蛋或招呼，决定此刻播哪组动作。彩蛋只在待机时出现，由状态机保证。 */
export function clipFor(state: PetState, cue?: PetCue | null): PetClipInfo {
  const [key, clip] = cue ? [cue, PET_EXTRA_CLIP[cue]] : [state, PET_STATE_CLIP[state]];
  return { ...clip, key, src: PET_SHEETS[clip.sheet], duration: DURATION[clip.sheet] };
}
