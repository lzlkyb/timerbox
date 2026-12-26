/**
 * 玥玥状态机：纯函数 reducer，不碰定时器，也不碰 DOM。
 *
 * 动画由业务事件驱动。执行、思考、聆听、等待确认这类状态用 enter / leave 成对进出，
 * 收到结束事件才让位；成功、关心、唤醒、招呼和彩蛋是一次性动作，到时间自动结束。
 * 调用方只需为 `dueOf` 返回的时刻设一个定时器，到点派发 tick——页面里不再有各自为政的定时器。
 */
import { PET_VIDEO_SECONDS, PET_EXTRA_CLIP, PET_STATE_MIN_MS, PET_STATE_PRIORITY, type PetGreeting, type PetIdleCue, type PetState } from "../api/agent.ts";
import { REACTION_MS, type PetReaction } from "./companionInteraction.ts";
import type { PetCue } from "./petClipLogic.ts";

export type { PetCue } from "./petClipLogic.ts";

/** 一次性动作播多久（毫秒）。彩蛋只在待机时出现，招呼只在没事时出现。 */
export const PET_FLASH_MS = Object.fromEntries(
  Object.keys(PET_EXTRA_CLIP).map(cue =>
    // 最远返程有一次转身，再留两个步态循环的移动时间。
    [cue, PET_VIDEO_SECONDS * 1000 * (cue === "walk" ? 3 : 1) + 200]),
) as Record<PetIdleCue | PetGreeting, number>;

/** 连续陪伴动作不重复；纯函数方便验证选择边界。 */
export function pickIdleCue(previous: PetIdleCue | null, random: number): PetIdleCue {
  const choices = (["walk", "sitToy", "handSuck", "roll", "look", "tilt", "sitDown"] as const).filter(cue => cue !== previous);
  return choices[Math.min(choices.length - 1, Math.max(0, Math.floor(random * choices.length)))];
}
/** 彩蛋间隔：待机时偶尔来一个，不按固定节拍播放 */
export const PET_CUE_GAP_MS: [number, number] = [24000, 42000];
/** 没有交互也没有待处理事项，这么久之后睡觉 */
export const PET_SLEEP_AFTER_MS = 300000;

export type PetEvent =
  | { type: "reaction"; kind: PetReaction; now: number }
  /** 一个业务状态开始，例如开始解析用户的话 */
  | { type: "enter"; state: PetState; source?: "local" | "sync"; now: number }
  /** 对应的业务状态收到结束事件，例如模型返回了 */
  | { type: "leave"; state: PetState; source?: "local" | "sync"; now: number }
  /** 已核对的业务结果。成功动作只会由它触发，不会比结果更早出现 */
  | { type: "result"; ok: boolean; now: number }
  | { type: "greet"; greeting: PetGreeting; now: number }
  | { type: "cue"; cue: PetCue; now: number }
  /** 用户在页面里有键鼠操作 */
  | { type: "activity"; now: number }
  | { type: "interrupt"; now: number }
  /** 会话面板打开或关闭。打开期间不睡、不出彩蛋 */
  | { type: "panel"; open: boolean; now: number }
  /** `dueOf` 指定的时刻到了 */
  | { type: "tick"; now: number; arrived?: "away" | "home" };

interface Flash { clip: PetState | PetCue; until: number; }

export interface PetMachine {
  /** 还没收到结束事件、继续占着舞台的业务状态 */
  holding: PetState[];
  reaction: { kind: PetReaction; until: number } | null;
  lastReactionAt: number | null;
  lastCelebratedAt: number | null;
  successCount: number;
  restPhase: "awake" | "play" | "drowsy";
  mood: "success" | "concern" | null;
  moodUntil: number;
  lastGreetAt: number | null;
  lastByeAt: number | null;
  /** 正在播放的一次性动作 */
  flash: Flash | null;
  sleeping: boolean;
  panelOpen: boolean;
  /** 最近一次交互或业务事件的时间 */
  quietSince: number;
  /** 下一个彩蛋的最早时间 */
  nextCueAt: number;
  /** 到了出彩蛋的时间，等调用方挑一个派发 */
  cuePending: boolean;
}

/**
 * 下一个彩蛋隔多久：落在上面的区间里，但每次不一样，不按固定节拍。
 * 由时刻算出来，状态机本身仍然是纯函数。
 */
export function cueGapAt(now: number): number {
  const span = PET_CUE_GAP_MS[1] - PET_CUE_GAP_MS[0];
  const mixed = Math.imul(Math.floor(now / 1000) ^ 0x9e3779b9, 2654435761) >>> 0;
  return PET_CUE_GAP_MS[0] + mixed % span;
}

export interface PetVisual {
  state: PetState;
  /** 此刻叠在状态上的彩蛋或招呼；没有就是 null */
  cue: PetCue | null;
  reaction: PetReaction | null;
}

/** 彩蛋和招呼的优先级：比待机高一点，但让位给所有业务状态（包括唤醒） */
const CUE_RANK = PET_STATE_PRIORITY.length - 1.5;
/** 睡觉和待机一样低，任何事都能把它叫起来 */
const REST_RANK = PET_STATE_PRIORITY.length - 1;

/** 优先级：数字小的先显示 */
function rank(clip: PetState | PetCue) {
  if (clip === "sleep") return REST_RANK;
  const index = PET_STATE_PRIORITY.indexOf(clip as PetState);
  return index < 0 ? CUE_RANK : index;
}

/** 没有业务在身、没在睡觉、也没有一次性动作在播 */
function atRest(m: PetMachine, now: number) {
  return !m.holding.length && !m.sleeping && !(m.flash && now < m.flash.until);
}

export function initialPet(now: number): PetMachine {
  return { reaction: null, lastReactionAt: null, lastCelebratedAt: null, successCount: 0, restPhase: "awake", mood: null, moodUntil: 0, lastGreetAt: null, lastByeAt: null, holding: [], flash: null, sleeping: false, panelOpen: false, quietSince: now, nextCueAt: now + PET_CUE_GAP_MS[1], cuePending: false };
}

export function reducePet(m: PetMachine, event: PetEvent, sleepAfter = PET_SLEEP_AFTER_MS): PetMachine {
  const { now } = event;
  switch (event.type) {
    case "interrupt":
      return m.flash && rank(m.flash.clip) === CUE_RANK && !["guide", "bye", "greet"].includes(m.flash.clip)
        ? { ...m, flash: null } : m;
    case "reaction": {
      if (event.kind === "pat" && m.reaction?.kind === "pat" && now < m.reaction.until) return m;
      if (event.kind === "pat" && m.flash?.clip === "greet") m = { ...m, flash: null };
      if (event.kind === "pat" || event.kind === "land") m = reducePet(m, { type: "interrupt", now });
      const blocked = m.holding.some(state => !["listening", "speaking"].includes(state));
      const allowedBusiness = event.kind === "guide" ? m.holding.includes("waitConfirm")
        : event.kind === "reassure" ? m.holding.includes("thinking") || m.holding.includes("executing")
        : !blocked && !m.sleeping && !(m.flash && now < m.flash.until);
      const automatic = event.kind === "tilt" || event.kind === "nod" || event.kind === "reassure";
      if (!allowedBusiness || (automatic && m.lastReactionAt !== null && now - m.lastReactionAt < 6000)) return m;
      return { ...m, lastReactionAt: now, reaction: { kind: event.kind, until: now + REACTION_MS[event.kind] } };
    }
    case "enter": {
      // 成功只能由已核对的结果触发，不能由点击或模型回复直接进入
      if (event.state === "success") return m;
      // 睡着时来了任何事都先醒来
      // 新一轮执行不能沿用上一轮的失败姿势或在结束后补播旧庆祝。持续的待处理事项仍由 holding 保留。
      const interrupt = event.state === "executing" || (m.flash && rank(m.flash.clip) === CUE_RANK);
      const base = { ...m, nextCueAt: now + cueGapAt(now), flash: interrupt ? null : m.flash, reaction: null, restPhase: "awake" as const, sleeping: false, quietSince: now };
      // 「需处理」由界面在出现待处理事项时进入，等用户决定才离开；结果带来的担心则是一次性的
      const min = event.state === "concern" ? undefined : PET_STATE_MIN_MS[event.state];
      if (min === undefined) return m.holding.includes(event.state) ? base : { ...base, holding: [...m.holding, event.state] };
      return { ...base, flash: { clip: event.state, until: now + min } };
    }
    case "leave":
      if (!m.holding.includes(event.state)) return m;
      return { ...m, holding: m.holding.filter(state => state !== event.state), quietSince: now, nextCueAt: now + cueGapAt(now),
        reaction: event.state === "waitConfirm" && m.reaction?.kind === "guide" ? null : m.reaction };
    case "result": {
      const state: PetState = event.ok ? "success" : "concern";
      // 连续成功保留开心情绪，但半分钟内不重复重启动画；失败始终及时回应。
      const repeated = event.ok && m.lastCelebratedAt !== null && now - m.lastCelebratedAt < 30000;
      const sameFailure = !event.ok && m.flash?.clip === "concern" && now < m.flash.until;
      const keepSuccess = m.flash?.clip === "success" && now < m.flash.until;
      const flash = sameFailure || (repeated && keepSuccess) ? m.flash
        : repeated ? null : { clip: state, until: now + PET_STATE_MIN_MS[state]! };
      return { ...m, reaction: null, restPhase: "awake", successCount: event.ok ? (repeated ? m.successCount + 1 : 1) : 0,
        lastCelebratedAt: event.ok && !repeated ? now : m.lastCelebratedAt,
        nextCueAt: now + cueGapAt(now), mood: state, moodUntil: now + 12000, sleeping: false, quietSince: now, flash };
    }
    case "greet": {
      // 告别可以顶掉还没播完的开场招呼（关面板时它常常还没播完），招呼可以顶掉彩蛋；
      // 但告别不顶告别、招呼不顶招呼，也不打断业务动作：庆祝、唤醒播完之前不插播
      const playing = m.flash && now < m.flash.until ? m.flash.clip : null;
      const free = !m.holding.length && !m.sleeping;
      const isGreeting = (clip: PetState | PetCue) => clip === "greet" || clip === "bye";
      const interruptible = playing === null || (rank(playing) === CUE_RANK
        && (event.greeting === "bye" ? playing !== "bye" : !isGreeting(playing)));
      if (!free || !interruptible || m.panelOpen) return m;
      const last = event.greeting === "greet" ? "lastGreetAt" : "lastByeAt";
      if (m[last] !== null && now - m[last] < 12000) return m;
      return { ...m, [last]: now, flash: { clip: event.greeting, until: now + PET_FLASH_MS[event.greeting] } };
    }
    case "cue": {
      if (event.cue === "guide") m = reducePet(m, { type: "interrupt", now });
      if (!atRest(m, now) || m.panelOpen || m.reaction) return { ...m, cuePending: false };
      const duration = event.cue === "guide" ? PET_VIDEO_SECONDS * 1000 + 200
        : PET_FLASH_MS[event.cue];
      return { ...m, cuePending: false, flash: { clip: event.cue, until: Math.ceil(now + duration) }, nextCueAt: now + cueGapAt(now) };
    }
    case "activity":
      return {
        ...m, reaction: m.reaction && ["guide", "thanks", "night", "bye", "pat"].includes(m.reaction.kind) ? m.reaction : null, restPhase: "awake", sleeping: false, quietSince: now, nextCueAt: now + cueGapAt(now),
        // 睡着被打扰：伸个懒腰再回到刚才的事情上
        flash: m.sleeping ? { clip: "wake", until: now + PET_STATE_MIN_MS.wake! } : reducePet(m, { type: "interrupt", now }).flash,
      };
    case "panel": {
      // 再次打开会话时，上一轮告别不能跟进聊天头像。
      const flash = event.open && m.flash?.clip === "bye" ? null
        : event.open ? reducePet(m, { type: "interrupt", now }).flash : m.flash;
      return { ...m, flash, reaction: null, restPhase: "awake", panelOpen: event.open, sleeping: false, quietSince: now, nextCueAt: now + cueGapAt(now), cuePending: false };
    }
    case "tick": {
      const next = { ...m };
      if (next.reaction && now >= next.reaction.until) next.reaction = null;
      if (!next.holding.length && !next.panelOpen && !next.sleeping) {
        const quiet = now - next.quietSince;
        next.restPhase = quiet >= sleepAfter - 60000 ? "drowsy" : quiet >= 60000 ? "play" : "awake";
      }
      if (now >= next.moodUntil) next.mood = null;
      if (next.flash && (now >= next.flash.until || (event.arrived && next.flash.clip === "walk"))) next.flash = null;
      if (!next.holding.length && !next.panelOpen && !next.flash && !next.sleeping && now - next.quietSince >= sleepAfter) next.sleeping = true;
      if (atRest(next, now) && !next.panelOpen && next.restPhase !== "drowsy" && now >= next.nextCueAt) {
        next.cuePending = true;
        next.nextCueAt = now + cueGapAt(now);
      }
      return next;
    }
  }
}

/** 此刻该显示什么：占着舞台的业务状态里优先级最高的，叠上还在播的一次性动作。 */
export function visualOf(m: PetMachine, now: number): PetVisual {
  const base = m.holding.reduce((best, state) => (rank(state) < rank(best) ? state : best), m.sleeping ? "sleep" : "idle");
  if (m.flash && now < m.flash.until && rank(m.flash.clip) < rank(base)) {
    const clip = m.flash.clip;
    return rank(clip) === CUE_RANK ? { state: base, cue: clip as PetCue, reaction: null } : { state: clip as PetState, cue: null, reaction: null };
  }
  const reaction = m.reaction && now < m.reaction.until ? m.reaction.kind : null;
  if (reaction === "guide" && m.holding.includes("waitConfirm")) return { state: base, cue: "guide", reaction };
  if (reaction === "thanks") return { state: base, cue: "greet", reaction };
  if (reaction === "night" || reaction === "bye") return { state: base, cue: "bye", reaction };
  return { state: base, cue: null, reaction };
}

/** 下一次需要派发 tick 的时刻；没有要等的事就是 null。 */
export function dueOf(m: PetMachine, sleepAfter = PET_SLEEP_AFTER_MS): number | null {
  const deadlines = [
    m.flash?.until, m.reaction?.until, m.mood ? m.moodUntil : undefined,
  ].filter((at): at is number => at !== undefined);
  if (!m.holding.length && !m.panelOpen && !m.sleeping) {
    if (m.cuePending) deadlines.push(m.nextCueAt);
    else {
      if (m.restPhase !== "drowsy") deadlines.push(Math.max(m.nextCueAt, m.flash?.until ?? 0));
      deadlines.push(m.restPhase === "drowsy" ? Math.max(m.quietSince + sleepAfter, m.flash?.until ?? 0)
        : m.quietSince + (m.restPhase === "awake" ? 60000 : sleepAfter - 60000));
    }
  }
  return deadlines.length ? Math.min(...deadlines) : null;
}
