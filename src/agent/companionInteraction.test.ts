import { describe, expect, it } from "vitest";
import { socialReaction } from "./companionInteraction";
import { initialPet, reducePet, visualOf } from "./petState";

describe("玥玥互动反馈", () => {
  it("只把独立的感谢和晚安短句识别为社交表达", () => {
    expect(socialReaction("谢谢你！")).toBe("thanks");
    expect(socialReaction("晚安玥玥")).toBe("night");
    expect(socialReaction("谢谢，帮我创建任务")).toBeNull();
  });

  it("连续成功在冷却期内不重播庆祝动作", () => {
    const first = reducePet(initialPet(0), { type: "result", ok: true, now: 100 });
    const second = reducePet(first, { type: "result", ok: true, now: 1000 });
    expect(second.successCount).toBe(2);
    expect(second.lastCelebratedAt).toBe(100);
    expect(second.flash).toBe(first.flash);
  });

  it("确认计划时展示指引动作，同时保留等确认业务状态", () => {
    const waiting = reducePet(initialPet(0), { type: "enter", state: "waitConfirm", now: 10 });
    const guided = reducePet(waiting, { type: "reaction", kind: "guide", now: 20 });
    expect(visualOf(guided, 21)).toMatchObject({ state: "waitConfirm", cue: "guide", reaction: "guide" });
    expect(visualOf(guided, 3000).state).toBe("waitConfirm");
  });

  it("感谢挥手、晚安挥别，复用现有角色动作素材", () => {
    const speaking = reducePet(initialPet(0), { type: "enter", state: "speaking", now: 10 });
    const thanked = reducePet(speaking, { type: "reaction", kind: "thanks", now: 20 });
    const night = reducePet(speaking, { type: "reaction", kind: "night", now: 7000 });
    expect(visualOf(thanked, 21)).toMatchObject({ cue: "greet", reaction: "thanks" });
    expect(visualOf(night, 7001)).toMatchObject({ cue: "bye", reaction: "night" });
  });

  it("安静陪伴阶段按玩耍、困倦逐步推进，活动后重置", () => {
    let pet = initialPet(0);
    pet = reducePet(pet, { type: "tick", now: 60000 });
    expect(pet.restPhase).toBe("play");
    pet = reducePet(pet, { type: "tick", now: 120000 });
    expect(pet.restPhase).toBe("drowsy");
    pet = reducePet(pet, { type: "activity", now: 120001 });
    expect(pet.restPhase).toBe("awake");
    expect(pet.sleeping).toBe(false);
  });
});
