import { describe, expect, it } from "vitest";
import { gazeFromPointer, leanDegForGaze, nextGazeDirection, pickEyeOverlay, sequenceSpec } from "./yueMotion";

// 守卫说明：期望值全部写字面量，不遍历被测常量表；若把映射表清空或改成自证，下列断言会立刻变红。

describe("gazeFromPointer", () => {
  // 画布 left=100, width=100：脸中线 x = 100 + 100*(120/256) = 146.875，死区 ±6 → 140.875..152.875
  it("按脸中线与死区决定看左、看右、正视", () => {
    expect(gazeFromPointer(180, 100, 100)).toBe(1);
    expect(gazeFromPointer(153, 100, 100)).toBe(1);
    expect(gazeFromPointer(110, 100, 100)).toBe(2);
    expect(gazeFromPointer(140.8, 100, 100)).toBe(2);   // 死区外向左
    expect(gazeFromPointer(140.875, 100, 100)).toBe(0); // 死区边界含在内（<=）
    expect(gazeFromPointer(146.875, 100, 100)).toBe(0);
    expect(gazeFromPointer(152.875, 100, 100)).toBe(0);
    expect(gazeFromPointer(0, 100, 0)).toBe(0); // 无宽度兜底正视，不瞎猜方向
  });
});

describe("nextGazeDirection 迟滞死区", () => {
  // left=100, width=100：脸中线 146.875；外门槛 ±8（154.875 / 138.875），回中内门槛 ±3（143.875 / 149.875）
  it("从正视离开需要越过外门槛，回中只需越过内门槛，避免中线附近眼球来回跳", () => {
    expect(nextGazeDirection(0, 154, 100, 100)).toBe(0);
    expect(nextGazeDirection(0, 156, 100, 100)).toBe(1);
    expect(nextGazeDirection(0, 138, 100, 100)).toBe(2);
    // 已经在看右时，回到旧的 6px 死区（x=151）不应弹回正视
    expect(nextGazeDirection(1, 151, 100, 100)).toBe(1);
    expect(nextGazeDirection(2, 142, 100, 100)).toBe(2);
    expect(nextGazeDirection(1, 149, 100, 100)).toBe(0);
    expect(nextGazeDirection(2, 144, 100, 100)).toBe(0);
    // 直接跨过中线到另一侧立即切向
    expect(nextGazeDirection(1, 130, 100, 100)).toBe(2);
    expect(nextGazeDirection(2, 165, 100, 100)).toBe(1);
    expect(nextGazeDirection(1, 156, 100, 0)).toBe(0);
  });
});

describe("leanDegForGaze 头部倾侧方向", () => {
  it("看右则身体向右微倾（正角度），看左为负，正视归零", () => {
    expect(leanDegForGaze(1)).toBe(3.5);
    expect(leanDegForGaze(2)).toBe(-3.5);
    expect(leanDegForGaze(0)).toBe(0);
  });
});

describe("sequenceSpec 整身素材映射", () => {
  it("摸头/谢谢/成功用 celebrate 12 帧，招呼/告别用各自 10 帧，其余不播整身序列", () => {
    expect(sequenceSpec("pat")).toMatchObject({ sheet: "celebrate", frames: 12 });
    expect(sequenceSpec("thanks")).toMatchObject({ sheet: "celebrate", frames: 12 });
    expect(sequenceSpec("success")).toMatchObject({ sheet: "celebrate", frames: 12 });
    expect(sequenceSpec("greet")).toMatchObject({ sheet: "greet-wave", frames: 10 });
    expect(sequenceSpec("bye")).toMatchObject({ sheet: "bye-wave", frames: 10 });
    const look = sequenceSpec("look");
    expect(look).toMatchObject({ sheet: "look-user", frames: 10 });
    expect(look!.seq).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    expect(look!.delays).toHaveLength(10);
    expect(sequenceSpec("idle")).toBeNull();
    expect(sequenceSpec("concern")).toBeNull();
    expect(sequenceSpec("night")).toBeNull();
    // 序列内所有帧号都是合法整数下标，末帧不在 seq 末尾之前变成 null
    const spec = sequenceSpec("greet")!;
    expect(spec.seq[spec.seq.length - 1]).toBe(9);
    expect(sequenceSpec("pat")!.seq).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
  });
});

describe("pickEyeOverlay 叠层优先级", () => {
  it("hidden 时不叠任何眼睛层", () => {
    expect(pickEyeOverlay({ lid: 1, gaze: 2, sleeping: false, hidden: true })).toBeNull();
    expect(pickEyeOverlay({ lid: 2, gaze: 0, sleeping: true, hidden: true })).toBeNull();
  });

  it("睡眠与全闭都取闭眼帧 2，不被视线方向顶掉", () => {
    expect(pickEyeOverlay({ lid: 0, gaze: 1, sleeping: true, hidden: false })).toEqual({ kind: "blink", index: 2 });
    expect(pickEyeOverlay({ lid: 2, gaze: 2, sleeping: false, hidden: false })).toEqual({ kind: "blink", index: 2 });
  });

  it("注视两侧时半闭不拽回居中，睁眼且无视线则不盖层", () => {
    expect(pickEyeOverlay({ lid: 1, gaze: 1, sleeping: false, hidden: false })).toEqual({ kind: "gaze", index: 1 });
    expect(pickEyeOverlay({ lid: 1, gaze: 2, sleeping: false, hidden: false })).toEqual({ kind: "gaze", index: 2 });
    expect(pickEyeOverlay({ lid: 0, gaze: 1, sleeping: false, hidden: false })).toEqual({ kind: "gaze", index: 1 });
    expect(pickEyeOverlay({ lid: 1, gaze: 0, sleeping: false, hidden: false })).toEqual({ kind: "blink", index: 1 });
    expect(pickEyeOverlay({ lid: 0, gaze: 0, sleeping: false, hidden: false })).toBeNull();
  });
});
