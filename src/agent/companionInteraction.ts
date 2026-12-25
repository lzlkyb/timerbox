import { PET_VIDEO_SECONDS } from "../api/agent.ts";

/** 社交意图只接受独立短句，不能因业务请求中出现「谢谢」「晚安」就触发。 */
export function socialReaction(text: string): "thanks" | "night" | "bye" | null {
  const clean = text.trim().replace(/[，。！!？?～~\s]/g, "");
  if (/^(谢谢(你|玥玥|宝宝)?|感谢|辛苦啦?|你真棒)$/.test(clean)) return "thanks";
  if (/^(晚安(玥玥|宝宝)?|睡觉吧|去睡吧)$/.test(clean)) return "night";
  if (/^(拜拜|再见|下次见|回头见)(啦|呀|玥玥|宝宝)?$/.test(clean)) return "bye";
  return null;
}

export type PetReaction = "tilt" | "nod" | "pat" | "thanks" | "night" | "bye" | "guide" | "reassure" | "land";
export const REACTION_MS: Record<PetReaction, number> = {
  tilt: 1600, nod: 1200, pat: PET_VIDEO_SECONDS * 1000, thanks: PET_VIDEO_SECONDS * 1000, night: 4000, bye: 4000,
  guide: PET_VIDEO_SECONDS * 1000, reassure: 2400, land: 700,
};
export const REACTION_TEXT: Record<PetReaction, string> = {
  tilt: "在看你呢", nod: "嗯嗯，我在听", pat: "嘿嘿，摸摸头好舒服",
  thanks: "收到你的夸夸啦", night: "晚安呀，想聊时再叫我", bye: "下次见呀",
  guide: "看看这张计划，确认后我才会动手", reassure: "我还在处理，进度会留在对话里",
  land: "站稳啦，就在这里陪你",
};
