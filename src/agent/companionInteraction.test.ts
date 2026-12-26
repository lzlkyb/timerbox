import { describe, expect, it } from "vitest";
import { socialReaction } from "./companionInteraction";
import { initialPet, reducePet, visualOf } from "./petState";

describe("玥玥互动反馈", () => {
  it("快速重开聊天立即收起告别，短时间反复开关不再挥别", () => {
    let pet = reducePet(initialPet(0), { type: "greet", greeting: "bye", now: 100 });
    expect(visualOf(pet, 101).cue).toBe("bye");
    pet = reducePet(pet, { type: "panel", open: true, now: 200 });
    expect(visualOf(pet, 201).cue).toBeNull();
    pet = reducePet(pet, { type: "panel", open: false, now: 300 });
    pet = reducePet(pet, { type: "greet", greeting: "bye", now: 300 });
    expect(pet.flash).toBeNull();
    pet = reducePet(pet, { type: "greet", greeting: "bye", now: 12100 });
    expect(visualOf(pet, 12101).cue).toBe("bye");
  });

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

  it("下一次执行接管上一次回执，重复失败不延长关切，未回执不庆祝", () => {
    const failed = reducePet(initialPet(0), { type: "result", ok: false, now: 100 });
    const repeated = reducePet(failed, { type: "result", ok: false, now: 500 });
    expect(repeated.flash).toBe(failed.flash);
    const retry = reducePet(repeated, { type: "enter", state: "executing", now: 600 });
    expect(visualOf(retry, 601).state).toBe("executing");
    const finished = reducePet(retry, { type: "leave", state: "executing", now: 700 });
    expect(visualOf(finished, 701).state).toBe("idle");
    const success = reducePet(finished, { type: "result", ok: true, now: 710 });
    expect(visualOf(success, 711).state).toBe("success");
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
    pet = reducePet(pet, { type: "tick", now: 240000 });
    expect(pet.restPhase).toBe("drowsy");
    pet = reducePet(pet, { type: "activity", now: 240001 });
    expect(pet.restPhase).toBe("awake");
    expect(pet.sleeping).toBe(false);
  });
});
