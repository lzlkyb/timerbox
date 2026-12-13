/**
 * 自绘标题栏的拖拽判定（壳体改造，2026-12-13）。
 *
 * 为什么不用 tauri 内置的 `data-tauri-drag-region`：内置脚本在 drag region 上
 * 收到 mousedown 就无条件 `invoke('plugin:window|start_dragging')`，不判断这一下
 * 是不是「从别的软件点进来、只是想把窗口拉到前台」。那种情况下鼠标动一两像素
 * 窗口就跟着跑，观感很差。cc-bridge 在同类形态下实测过这个问题，这里沿用同一套
 * 判定（激活宽容期内只激活、不拖动）。
 *
 * 纯函数放在这里是为了能直接测：`shouldStartDrag` 没有 DOM 依赖。
 */

/**
 * 窗口获得焦点后多久之内的 mousedown 视为「本次点击触发的激活」。
 *
 * 用时间窗而不是 `document.hasFocus()`：mousedown 派发时焦点已经到手，
 * hasFocus() 恒为 true，区分不出「刚被这次点击激活」。
 * 400ms 在手速上限内仍算同一次点击；误判代价只是第一下不动窗口，
 * 漏判的代价是窗口被拖走——两害相权取宽。
 */
export const ACTIVATE_GRACE_MS = 400;

/** 这些元素上的 mousedown 是正常交互（点按钮、选文本），既不拖窗口也不吞事件。 */
export const INTERACTIVE_SELECTOR = [
  "button",
  "a",
  "input",
  "select",
  "textarea",
  "label",
  "summary",
  "[role='button']",
  "[role='link']",
  "[role='menuitem']",
  "[role='tab']",
  "[role='checkbox']",
  "[role='radio']",
  "[role='switch']",
  "[contenteditable='true']",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

/**
 * 这次 mousedown 是否应该启动窗口拖动。
 *
 * @param now       当前时间（`performance.now()`）
 * @param focusedAt 窗口最近一次获得焦点的时间；`0` 表示没记录过
 *                  （组件刚挂载、窗口本来就在前台，按已聚焦处理）
 * @param focused   窗口此刻是否处于聚焦态
 */
export function shouldStartDrag(now: number, focusedAt: number, focused: boolean): boolean {
  // 窗口在后台：这一下只能用来激活，不能拖
  if (!focused) return false;
  // 几毫秒前才拿到焦点 ⇒ 同样是这次点击触发的激活
  if (focusedAt > 0 && now - focusedAt < ACTIVATE_GRACE_MS) return false;
  return true;
}
