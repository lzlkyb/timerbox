import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { planStride, walkDistance, walkSpace } from "./petRoam";
import { approachPet, dispatch, getPet, resetPet, subscribe, trackPetActivity } from "./petStore";
import { dueOf, initialPet, PET_FLASH_MS, reducePet, visualOf } from "./petState";
import { LOCAL_PREFERENCES_KEY, loadLocalPreferences, saveLocalPreferences } from "./localPreferences";
import { recentlyDragged, resetPetSpots, setPetSpot } from "./petSpots";
import { socialReaction } from "./companionInteraction";

describe("窗口漫步", () => {
  it("向左不反放，左侧返程先转身，活泼模式长距离向右才小跑", () => {
    expect(planStride(0, -200, true)).toEqual({ turn: false, stride: "walk-left" });
    expect(planStride(200, -200, true)).toEqual({ turn: false, stride: "walk-left" });
    expect(planStride(-160, 160, false)).toEqual({ turn: true, stride: "walk-right" });
    expect(planStride(-160, 160, true)).toEqual({ turn: true, stride: "jog" });
    expect(planStride(-20, 20, true)).toEqual({ turn: false, stride: "walk-right" });
    expect(PET_FLASH_MS.walk).toBeGreaterThan(4000 + 260 / 35 * 1000);
  });
  const area = { left: 20, right: 900, top: 0, bottom: 180 };
  const body = { left: 640, right: 740, top: 5, bottom: 105 };
  it("只走连续空白，离开时避让任务和按钮，原路可回", () => {
    const blocks = [{ ...body, left: 20, right: 500 }, { ...body, left: 762, right: 880 }, { ...area, top: 110 }];
    const space = walkSpace(area, body, blocks);
    expect(space).toEqual({ left: 124, right: 6 });
    expect(walkDistance(space, 0, 1)).toBe(-124);
    expect(walkDistance(walkSpace(area, { ...body, left: 516, right: 616 }, blocks), -124, 0)).toBe(124);
    expect(walkDistance(walkSpace(area, body, []), 0, 1)).toBe(-260);
    expect(walkDistance({ left: 0, right: 200 }, 0, 0)).toBe(80);
  });
  it("路径遇阻、窗口太小、手动位置不在安全带内就停止", () => {
    expect(walkDistance({ left: 79, right: 79 }, 0, .9)).toBe(0);
    expect(walkDistance({ left: 190, right: 50 }, -60, .2)).toBe(0);
    expect(walkSpace(area, body, [body])).toBeNull();
    expect(walkSpace(area, body, [{ ...body, left: 752, right: 880 }])).toBeNull();
    expect(walkSpace(area, { ...body, top: -12 }, [])).toBeNull();
  });
});

describe("陪伴节奏", () => {
  let off: () => void;
  beforeEach(() => {
    localStorage.clear();
    vi.useFakeTimers();
    resetPet();
    off = subscribe(() => {});
  });
  afterEach(() => {
    off();
    resetPetSpots();
    localStorage.clear();
    document.documentElement.removeAttribute("data-panel-paused");
    vi.useRealTimers();
    vi.restoreAllMocks();
  });
  it("旧偏好和异常缩放回到标准，切换陪伴方式保留合法尺寸", () => {
    expect(loadLocalPreferences().petScale).toBe(1);
    localStorage.setItem(LOCAL_PREFERENCES_KEY, JSON.stringify({ petScale: -1 }));
    expect(loadLocalPreferences().petScale).toBe(1);
    saveLocalPreferences({ petScale: 0.75 });
    saveLocalPreferences({ companionMode: "quiet" });
    expect(loadLocalPreferences().petScale).toBe(0.75);
  });
  it("兼容旧设置，手动拖动仅保护当前页三分钟", () => {
    localStorage.setItem(LOCAL_PREFERENCES_KEY, JSON.stringify({ companionMode: "lively", sleepMinutes: -1 }));
    expect(loadLocalPreferences()).toMatchObject({ companionMode: "lively", autoWalk: true, sleepMinutes: 5 });
    setPetSpot("plan", { x: 300, y: 20 });
    expect(recentlyDragged("plan")).toBe(true);
    expect(recentlyDragged("logs")).toBe(false);
    vi.advanceTimersByTime(180000);
    expect(recentlyDragged("plan")).toBe(false);
  });
  it("坐稳后起身，业务抢占时不再补播", () => {
    dispatch({ type: "cue", cue: "sitDown", now: Date.now() });
    vi.advanceTimersByTime(PET_FLASH_MS.sitDown);
    expect(getPet().flash?.clip).toBe("standUp");
    vi.advanceTimersByTime(PET_FLASH_MS.standUp);
    expect(getPet().flash).toBeNull();
    dispatch({ type: "cue", cue: "sitDown", now: Date.now() });
    dispatch({ type: "enter", state: "thinking", now: Date.now() });
    vi.advanceTimersByTime(PET_FLASH_MS.sitDown);
    expect(getPet().flash).toBeNull();
  });
  it("坐下跨过困倦时刻时，先站起来再打哈欠，揉眼后不重播", () => {
    const now = Date.now();
    dispatch({ type: "cue", cue: "sitDown", now: now + 239000 });
    dispatch({ type: "tick", now: now + 240000 });
    expect(getPet().flash?.clip).toBe("sitDown");
    for (const expected of ["standUp", "yawn", "rubEyes", undefined]) {
      dispatch({ type: "tick", now: getPet().flash!.until });
      expect(getPet().flash?.clip).toBe(expected);
    }
  });
  it("真实调度从空闲歪头、漫步到坐下和起身，困倦后只执行一次睡前动作", () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    saveLocalPreferences({ sleepMinutes: 3 });
    const actions: string[] = [];
    const unsubscribe = subscribe(() => {
      const clip = getPet().flash?.clip;
      if (clip && actions[actions.length - 1] !== clip) actions.push(clip);
    });
    try {
      vi.advanceTimersByTime(180000);
      expect(actions.slice(0, 4)).toEqual(["tilt", "walk", "sitDown", "standUp"]);
      expect(actions.slice(-2)).toEqual(["yawn", "rubEyes"]);
      expect(actions.filter(c => c === "yawn")).toHaveLength(1);
      expect(getPet().sleeping).toBe(true);
    } finally { unsubscribe(); }
  });
  it("漫步跨入困倦时在抵达后才打哈欠，打断后不再补播", () => {
    const now = Date.now();
    for (const interrupt of [true, false]) {
      resetPet(now);
      dispatch({ type: "cue", cue: "walk", now: now + 239000 });
      dispatch({ type: "tick", now: now + 240000 });
      expect(getPet().flash?.clip).toBe("walk");
      if (interrupt) dispatch({ type: "interrupt", now: now + 241000 });
      dispatch({ type: "tick", arrived: "home", now: now + 242000 });
      expect(getPet().flash?.clip).toBe(interrupt ? undefined : "yawn");
    }
  });
  it("安静陪伴下不补播睡前动作", () => {
    saveLocalPreferences({ companionMode: "quiet" });
    vi.advanceTimersByTime(240000);
    expect(getPet().flash).toBeNull();
  });
  it("进入困倦后先打哈欠，再揉眼睛，键鼠操作取消后续", () => {
    saveLocalPreferences({ sleepMinutes: 3 });
    dispatch({ type: "tick", now: Date.now() + 120000 });
    expect(getPet().flash?.clip).toBe("yawn");
    dispatch({ type: "tick", now: Date.now() + 120000 + PET_FLASH_MS.yawn });
    expect(getPet().flash?.clip).toBe("rubEyes");
    resetPet();
    dispatch({ type: "cue", cue: "yawn", now: Date.now() });
    dispatch({ type: "activity", now: Date.now() });
    vi.advanceTimersByTime(PET_FLASH_MS.yawn);
    expect(getPet().flash).toBeNull();
  });
  it.each([3, 5, 10] as const)("休息时间 %i 分钟，提前一分钟困倦", sleepMinutes => {
    saveLocalPreferences({ sleepMinutes });
    vi.advanceTimersByTime((sleepMinutes - 1) * 60000);
    expect(getPet().restPhase).toBe("drowsy");
    vi.advanceTimersByTime(60000);
    expect(getPet().sleeping).toBe(true);
    dispatch({ type: "activity", now: Date.now() });
    expect(getPet().flash?.clip).toBe("wake");
  });
  it("临睡前仍有动作时不重复触发过期定时器", () => {
    const cue = reducePet(initialPet(0), { type: "cue", cue: "guide", now: 299999 });
    const waiting = reducePet(cue, { type: "tick", now: 300000 });
    expect(dueOf(waiting)).toBe(waiting.flash?.until);
  });
  it("视频换源的尺寸变化不会中断，窗口缩放会中断", () => {
    const stop = trackPetActivity();
    const video = document.body.appendChild(document.createElement("video"));
    try {
      dispatch({ type: "cue", cue: "walk", now: Date.now() });
      video.dispatchEvent(new Event("resize"));
      expect(getPet().flash?.clip).toBe("walk");
      window.dispatchEvent(new Event("resize"));
      expect(getPet().flash).toBeNull();
    } finally { stop(); video.remove(); }
  });
  it("窗口失焦中止漫步，重新聚焦只回应一次", () => {
    dispatch({ type: "cue", cue: "walk", now: Date.now() });
    window.dispatchEvent(new Event("blur"));
    expect(getPet().flash).toBeNull();
    vi.advanceTimersByTime(65000);
    window.dispatchEvent(new Event("focus"));
    expect(getPet().flash?.clip).toBe("look");
  });
  it("走动遇到鼠标先停下，长按抚摸取消延迟招呼", () => {
    vi.advanceTimersByTime(42000);
    expect(getPet().flash?.clip).toBe("walk");
    approachPet();
    expect(getPet().flash?.clip).toBe("look");
    dispatch({ type: "reaction", kind: "pat", now: Date.now() });
    vi.advanceTimersByTime(3000);
    expect(visualOf(getPet(), Date.now())).toMatchObject({ reaction: "pat", cue: null });
  });
  it("再次靠近时歪头，不重复挥手，抚摸不会反复重新计时", () => {
    approachPet();
    vi.advanceTimersByTime(7500);
    approachPet();
    expect(getPet().flash?.clip).toBe("tilt");
    dispatch({ type: "reaction", kind: "pat", now: Date.now() });
    const first = getPet().reaction;
    vi.advanceTimersByTime(500);
    dispatch({ type: "reaction", kind: "pat", now: Date.now() });
    expect(getPet().reaction).toBe(first);
    expect(first?.kind).toBe("pat");
  });
  it.each([{ fixedPosition: true }, { autoWalk: false }, { companionMode: "quiet" as const },
    { doNotDisturb: { enabled: true, startHour: 0, endHour: 0 } }])("关闭或限制走动生效 %j", patch => {
    saveLocalPreferences(patch);
    vi.advanceTimersByTime(getPet().nextCueAt - Date.now());
    vi.advanceTimersByTime(getPet().nextCueAt - Date.now());
    expect(getPet().flash?.clip).not.toBe("walk");
  });
  it.each([[10000, null], [60000, "look"], [190000, "greet"], [330000, "wake"], [610000, "greet"]] as const)("收起 %i 毫秒后按离开时长回应", (ms, clip) => {
    const show = (paused: boolean) => {
      document.documentElement.toggleAttribute("data-panel-paused", paused);
      document.dispatchEvent(new Event("timerbox:panel-activity"));
    };
    show(true);
    vi.advanceTimersByTime(ms);
    show(false);
    expect(getPet().flash?.clip ?? null).toBe(clip);
  });
  it("对话和本机执行独立结束，业务期间不会招手", () => {
    const now = Date.now();
    dispatch({ type: "enter", state: "executing", now });
    dispatch({ type: "enter", state: "executing", source: "local", now });
    dispatch({ type: "leave", state: "executing", now });
    approachPet();
    vi.advanceTimersByTime(60000);
    expect(visualOf(getPet(), Date.now())).toMatchObject({ state: "executing", cue: null });
    expect(socialReaction("再见玥玥！")).toBe("bye");
    expect(socialReaction("拜拜，明早提醒我")).toBeNull();
  });
});
