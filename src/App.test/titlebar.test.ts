import { expect, test } from "vitest";
import { ACTIVATE_GRACE_MS, INTERACTIVE_SELECTOR, shouldStartDrag } from "../App/titlebar";

/**
 * 拖拽判定的边界。
 *
 * 这两条不是「覆盖率」：判错的代价方向很不对称。放宽了，从别的软件点进来那一下
 * 就会把窗口拖走（cc-bridge 收到过的真实反馈）；收紧了，只是第一下点了没反应。
 */
test("窗口在后台时，这一下只负责激活，不启动拖动", () => {
  expect(shouldStartDrag(10_000, 0, false)).toBe(false);
  expect(shouldStartDrag(10_000, 10_000, false)).toBe(false);
});

test("刚拿到焦点的那一下算激活，不拖", () => {
  expect(shouldStartDrag(1_000, 1_000, true)).toBe(false);
  expect(shouldStartDrag(1_000, 1_000 - (ACTIVATE_GRACE_MS - 1), true)).toBe(false);
});

test("焦点稳定后（含从未记录过）正常拖动", () => {
  expect(shouldStartDrag(1_000, 1_000 - ACTIVATE_GRACE_MS, true)).toBe(true);
  expect(shouldStartDrag(1_000, 0, true)).toBe(true);
});

test("交互元素不会被当成拖拽起点", () => {
  for (const tag of ["button", "input", "a", "select", "textarea"]) {
    expect(document.createElement(tag).closest(INTERACTIVE_SELECTOR)).toBeTruthy();
  }
  // 普通容器（品牌区空白）才是可拖区
  expect(document.createElement("div").closest(INTERACTIVE_SELECTOR)).toBeNull();
});
