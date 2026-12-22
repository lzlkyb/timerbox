/**
 * 玥玥状态机：纯函数 reducer，不碰定时器，也不碰 DOM。
 *
 * 动画由业务事件驱动。执行、思考、聆听、等待确认这类状态用 enter / leave 成对进出，
 * 收到结束事件才让位；成功、关心、唤醒、招呼和彩蛋是一次性动作，到时间自动结束。
 * 调用方只需为 `dueOf` 返回的时刻设一个定时器，到点派发 tick——页面里不再有各自为政的定时器。
 */
import { PET_STATE_MIN_MS, PET_STATE_PRIORITY, type PetGreeting, type PetIdleCue, type PetState } from "../api/agent.ts";
import type { PetCue } from "./petClipLogic";

export type { PetCue } from "./petClipLogic";

/** 一次性动作播多久（毫秒）。彩蛋只在待机时出现，招呼只在没事时出现。 */
export const PET_FLASH_MS: Record<PetIdleCue | PetGreeting, number> = {
  walk: 2200, sitToy: 2400, handSuck: 1400, roll: 1900, greet: 1100, bye: 1100,
};
/** 彩蛋间隔：待机时偶尔来一个，不按固定节拍播放 */
export const PET_CUE_GAP_MS: [number, number] = [45000, 90000];
/** 没有交互也没有待处理事项，这么久之后睡觉 */
export const PET_SLEEP_AFTER_MS = 180000;

export type PetEvent =
  /** 一个业务状态开始，例如开始解析用户的话 */
  | { type: "enter"; state: PetState; now: number }
  /** 对应的业务状态收到结束事件，例如模型返回了 */
  | { type: "leave"; state: PetState; now: number }
  /** 已核对的业务结果。成功动作只会由它触发，不会比结果更早出现 */
  | { type: "result"; ok: boolean; now: number }
  | { type: "greet"; greeting: PetGreeting; now: number }
  | { type: "cue"; cue: PetCue; now: number }
  /** 用户在页面里有键鼠操作 */
  | { type: "activity"; now: number }
  /** 会话面板打开或关闭。打开期间不睡、不出彩蛋 */
  | { type: "panel"; open: boolean; now: number }
  /** `dueOf` 指定的时刻到了 */
  | { type: "tick"; now: number };

interface Flash { clip: PetState | PetCue; until: number; }

export interface PetMachine {
  /** 还没收到结束事件、继续占着舞台的业务状态 */
  holding: PetState[];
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
  return { holding: [], flash: null, sleeping: false, panelOpen: false, quietSince: now, nextCueAt: now + PET_CUE_GAP_MS[1], cuePending: false };
}

export function reducePet(m: PetMachine, event: PetEvent): PetMachine {
  const { now } = event;
  switch (event.type) {
    case "enter": {
      // 成功只能由已核对的结果触发，不能由点击或模型回复直接进入
      if (event.state === "success") return m;
      // 睡着时来了任何事都先醒来
      const base = { ...m, sleeping: false, quietSince: now };
      // 「需处理」由界面在出现待处理事项时进入，等用户决定才离开；结果带来的担心则是一次性的
      const min = event.state === "concern" ? undefined : PET_STATE_MIN_MS[event.state];
      if (min === undefined) return m.holding.includes(event.state) ? base : { ...base, holding: [...m.holding, event.state] };
      return { ...base, flash: { clip: event.state, until: now + min } };
    }
    case "leave":
      return { ...m, holding: m.holding.filter(state => state !== event.state), quietSince: now };
    case "result": {
      const state: PetState = event.ok ? "success" : "concern";
      return { ...m, sleeping: false, quietSince: now, flash: { clip: state, until: now + PET_STATE_MIN_MS[state]! } };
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
      return { ...m, flash: { clip: event.greeting, until: now + PET_FLASH_MS[event.greeting] } };
    }
    case "cue": {
      if (!atRest(m, now) || m.panelOpen) return { ...m, cuePending: false };
      return { ...m, cuePending: false, flash: { clip: event.cue, until: now + (event.cue === "guide" ? 1500 : PET_FLASH_MS[event.cue]) }, nextCueAt: event.cue === "guide" ? m.nextCueAt : now + cueGapAt(now) };
    }
    case "activity":
      return {
        ...m, sleeping: false, quietSince: now, nextCueAt: now + cueGapAt(now),
        // 睡着被打扰：伸个懒腰再回到刚才的事情上
        flash: m.sleeping ? { clip: "wake", until: now + PET_STATE_MIN_MS.wake! } : m.flash,
      };
    case "panel":
      return { ...m, panelOpen: event.open, sleeping: false, quietSince: now, cuePending: false };
    case "tick": {
      const next = { ...m };
      if (next.flash && now >= next.flash.until) next.flash = null;
      if (!next.holding.length && !next.panelOpen && !next.flash && !next.sleeping && now - next.quietSince >= PET_SLEEP_AFTER_MS) next.sleeping = true;
      if (atRest(next, now) && !next.panelOpen && now >= next.nextCueAt) {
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
    return rank(clip) === CUE_RANK ? { state: base, cue: clip as PetCue } : { state: clip as PetState, cue: null };
  }
  return { state: base, cue: null };
}

/** 下一次需要派发 tick 的时刻；没有要等的事就是 null。 */
export function dueOf(m: PetMachine): number | null {
  if (m.flash) return m.flash.until;
  if (m.holding.length || m.panelOpen || m.sleeping) return null;
  return Math.min(m.nextCueAt, m.quietSince + PET_SLEEP_AFTER_MS);
}
