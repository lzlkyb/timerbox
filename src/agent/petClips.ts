/**
 * 玥玥的动作素材，按名字取。首页舞台、会话面板和计划卡都从这里拿同一份，
 * 换素材只改这里。每张图都是 256×256 的横排精灵图：站立身高 228px，脚底在 y=241，
 * 头的大小在各张之间一致，所以状态切换时人物不缩放也不跳位。
 */
import type { PetState } from "../api/agent";
import { clipForSheets, type PetClipInfo, type PetCue } from "./petClipLogic";
import avatar from "../assets/pet/avatar.png";
import idleLoop from "../assets/pet/idle-loop.png";
import walkLoop from "../assets/pet/walk-loop.png";
import greetWave from "../assets/pet/greet-wave.png";
import byeWave from "../assets/pet/bye-wave.png";
import listen from "../assets/pet/listen.png";
import thinkRead from "../assets/pet/think-read.png";
import pointGuide from "../assets/pet/point-guide.png";
import waitConfirm from "../assets/pet/wait-confirm.png";
import celebrate from "../assets/pet/celebrate.png";
import concerned from "../assets/pet/concerned.png";
import sleep from "../assets/pet/sleep.png";
import stretch from "../assets/pet/stretch.png";
import sitToy from "../assets/pet/sit-toy.png";
import rollPlay from "../assets/pet/roll-play.png";
import handSuck from "../assets/pet/hand-suck.png";
import talkLoop from "../assets/pet/talk-loop.png";
import workingLoop from "../assets/pet/working-loop.png";
import noticeCard from "../assets/pet/notice-card.png";
import lookUser from "../assets/pet/look-user.png";

export type { PetClipInfo, PetCue };

/** 聊天头像：裁自待机循环首帧，和首页人物同一套素材。 */
export const petAvatar = avatar;

export const PET_SHEETS: Record<string, string> = {
  "idle-loop": idleLoop, "walk-loop": walkLoop, "greet-wave": greetWave, "bye-wave": byeWave, listen, "think-read": thinkRead,
  "point-guide": pointGuide, "wait-confirm": waitConfirm, celebrate, concerned, sleep, stretch, "sit-toy": sitToy,
  "roll-play": rollPlay, "hand-suck": handSuck, "talk-loop": talkLoop,
  "working-loop": workingLoop, "notice-card": noticeCard, "look-user": lookUser,
};

export function clipFor(state: PetState, cue?: PetCue | null): PetClipInfo {
  return clipForSheets(PET_SHEETS, state, cue);
}
