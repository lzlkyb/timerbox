/**
 * 玥玥的动作素材，按名字取。首页舞台、会话面板和计划卡都从这里拿同一份，
 * 换素材只改这里。每段都是 512px「叠加版」MP4（上半颜色、下半 alpha 灰度，24fps），
 * 运行时由 PetVideo 用 canvas 合成透明；不用 WebM 透明通道，因为 macOS WKWebView 会把它丢弃。
 * 文件名与旧精灵图同名，状态映射不用改。
 */
import type { PetState } from "../api/agent";
import { clipForSheets, type PetClipInfo, type PetCue } from "./petClipLogic";
import avatar from "../assets/pet/avatar.png";
import idleLoop from "../assets/pet-video/idle-loop.mp4";
import walkLoop from "../assets/pet-video/walk-loop.mp4";
import greetWave from "../assets/pet-video/greet-wave.mp4";
import byeWave from "../assets/pet-video/bye-wave.mp4";
import listen from "../assets/pet-video/listen.mp4";
import thinkRead from "../assets/pet-video/think-read.mp4";
import pointGuide from "../assets/pet-video/point-guide.mp4";
import waitConfirm from "../assets/pet-video/wait-confirm.mp4";
import celebrate from "../assets/pet-video/celebrate.mp4";
import concerned from "../assets/pet-video/concerned.mp4";
import sleep from "../assets/pet-video/sleep.mp4";
import stretch from "../assets/pet-video/stretch.mp4";
import sitToy from "../assets/pet-video/sit-toy.mp4";
import rollPlay from "../assets/pet-video/roll-play.mp4";
import handSuck from "../assets/pet-video/hand-suck.mp4";
import talkLoop from "../assets/pet-video/talk-loop.mp4";
import workingLoop from "../assets/pet-video/working-loop.mp4";
import noticeCard from "../assets/pet-video/notice-card.mp4";
import lookUser from "../assets/pet-video/look-user.mp4";

export type { PetClipInfo, PetCue };

/** 聊天头像：裁自待机循环首帧，和首页人物同一套素材。 */
export const petAvatar = avatar;

/** 状态/彩蛋动作的视频素材，键名与 PET_STATE_CLIP / PET_EXTRA_CLIP 的 sheet 一致。 */
export const PET_VIDEOS: Record<string, string> = {
  "idle-loop": idleLoop, "walk-loop": walkLoop, "greet-wave": greetWave, "bye-wave": byeWave, listen, "think-read": thinkRead,
  "point-guide": pointGuide, "wait-confirm": waitConfirm, celebrate, concerned, sleep, stretch, "sit-toy": sitToy,
  "roll-play": rollPlay, "hand-suck": handSuck, "talk-loop": talkLoop,
  "working-loop": workingLoop, "notice-card": noticeCard, "look-user": lookUser,
};

// 独立动作按文件名接入。未交付的片段不出现在预览或自动播放列表里。
const additions = import.meta.glob<string>("../assets/pet-video/{walk-left,walk-right,turn,jog,sit-down,stand-up,tilt,yawn,rub-eyes,rest}.mp4", { eager: true, import: "default" });
for (const [path, url] of Object.entries(additions)) PET_VIDEOS[path.split("/").pop()!.slice(0, -4)] = url;

export function clipFor(state: PetState, cue?: PetCue | null): PetClipInfo {
  return clipForSheets(PET_VIDEOS, state, cue);
}
