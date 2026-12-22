/**
 * 设计稿的素材映射：逻辑与正式应用共用（src/agent/petClipLogic.ts），
 * 只是图片走 `?inline` 内联成 data URL，单文件 HTML 不依赖外部资源。
 */
import type { PetState } from '../../src/api/agent';
import { clipForSheets, type PetClipInfo, type PetCue } from '../../src/agent/petClipLogic';
import avatar from '../../src/assets/pet/avatar.png?inline';
import idleLoop from '../../src/assets/pet/idle-loop.png?inline';
import walkLoop from '../../src/assets/pet/walk-loop.png?inline';
import greetWave from '../../src/assets/pet/greet-wave.png?inline';
import byeWave from '../../src/assets/pet/bye-wave.png?inline';
import listen from '../../src/assets/pet/listen.png?inline';
import thinkRead from '../../src/assets/pet/think-read.png?inline';
import pointGuide from '../../src/assets/pet/point-guide.png?inline';
import waitConfirm from '../../src/assets/pet/wait-confirm.png?inline';
import celebrate from '../../src/assets/pet/celebrate.png?inline';
import concerned from '../../src/assets/pet/concerned.png?inline';
import sleep from '../../src/assets/pet/sleep.png?inline';
import stretch from '../../src/assets/pet/stretch.png?inline';
import sitToy from '../../src/assets/pet/sit-toy.png?inline';
import rollPlay from '../../src/assets/pet/roll-play.png?inline';
import handSuck from '../../src/assets/pet/hand-suck.png?inline';
import talkLoop from '../../src/assets/pet/talk-loop.png?inline';
import workingLoop from '../../src/assets/pet/working-loop.png?inline';
import noticeCard from '../../src/assets/pet/notice-card.png?inline';
import lookUser from '../../src/assets/pet/look-user.png?inline';

export type { PetClipInfo, PetCue };

/** 聊天头像：裁自待机循环首帧，和首页人物同一套素材。 */
export const petAvatar = avatar;

export const PET_SHEETS: Record<string, string> = {
  'idle-loop': idleLoop, 'walk-loop': walkLoop, 'greet-wave': greetWave, 'bye-wave': byeWave, listen, 'think-read': thinkRead,
  'point-guide': pointGuide, 'wait-confirm': waitConfirm, celebrate, concerned, sleep, stretch, 'sit-toy': sitToy,
  'roll-play': rollPlay, 'hand-suck': handSuck, 'talk-loop': talkLoop,
  'working-loop': workingLoop, 'notice-card': noticeCard, 'look-user': lookUser,
};

export function clipFor(state: PetState, cue?: PetCue | null): PetClipInfo {
  return clipForSheets(PET_SHEETS, state, cue);
}
