const reducedQuery = "(prefers-reduced-motion: reduce)";
const running = new Map<Element, Animation>();

export function motionAllowed() {
  const root = document.documentElement;
  return !document.hidden && !root.hasAttribute("data-panel-paused") &&
    root.dataset.reduceMotion !== "true" && !window.matchMedia?.(reducedQuery).matches;
}

/** 快速重复操作只保留最后一次过渡。未实现 WAAPI 的环境直接显示最终状态。 */
export function animateUI(el: Element | null, frames: Keyframe[], duration = 180) {
  if (!el?.animate || !motionAllowed()) return;
  running.get(el)?.cancel();
  const animation = el.animate(frames, { duration, easing: "cubic-bezier(.2,.75,.25,1)" });
  running.set(el, animation);
  const release = () => {
    if (running.get(el) === animation) running.delete(el);
  };
  animation.finished.then(release, release);
  return animation;
}

/** 弹窗退场期间保留遮罩，防止重复提交或点击穿透。取消动效时仍须完成关闭。 */
export function exitMotion(el: HTMLElement | null, done: () => void) {
  if (el?.hasAttribute("data-exiting")) return;
  if (!el?.animate || !motionAllowed()) return done();
  const drawer = el.matches(".plan-drawer:not(.ed-dialog)");
  const animation = animateUI(el, [
    { opacity: getComputedStyle(el).opacity },
    { opacity: 0, translate: drawer ? "22px 0" : "0 4px" },
  ], 140);
  if (!animation) return done();
  el.setAttribute("data-exiting", "");
  el.inert = true;
  const finish = () => {
    if (!el.isConnected) return;
    el.removeAttribute("data-exiting");
    el.inert = false;
    done();
  };
  animation.finished.then(finish, finish);
}

// 新建任务使用 portal，减少动画必须覆盖整个文档，而非只影响工作区的后代。
export function observeMotion(reduced: boolean) {
  const root = document.documentElement;
  const system = window.matchMedia?.(reducedQuery);
  const sync = () => {
    root.dataset.reduceMotion = String(reduced || !!system?.matches);
    root.toggleAttribute("data-motion-hidden", document.hidden);
    if (!motionAllowed()) running.forEach(animation => animation.cancel());
  };
  sync();
  system?.addEventListener?.("change", sync);
  document.addEventListener("visibilitychange", sync);
  document.addEventListener("timerbox:panel-activity", sync);
  return () => {
    system?.removeEventListener?.("change", sync);
    document.removeEventListener("visibilitychange", sync);
    document.removeEventListener("timerbox:panel-activity", sync);
    delete root.dataset.reduceMotion;
    delete root.dataset.motionHidden;
  };
}

// 从实际选中状态驱动，键盘导航、快捷入口与鼠标点击共用同一个选中底色。
export function followSelection() {
  const groups = ".sidebar-nav,.settings-directory,.task-filter,.plan-modes,.cloud-section-nav,.cloud-admin-nav";
  const observer = new MutationObserver(changes => {
    if (!motionAllowed()) return;
    for (const { target, oldValue } of changes) {
      if (!(target instanceof HTMLButtonElement) || (oldValue !== "page" && oldValue !== "true")) continue;
      const group = target.parentElement;
      if (!group?.matches(groups)) continue;
      const next = group.querySelector<HTMLElement>(":scope > button:is([aria-pressed=true],[aria-current=page],[aria-selected=true])");
      if (!next || next === target) continue;
      const from = target.getBoundingClientRect(), to = next.getBoundingClientRect();
      if (!from.width || !to.width) continue;
      // 换行时不穿过其他标签。仅移动背景，文字、焦点和点击区域始终在原位。
      const x = from.left - to.left, y = from.top - to.top;
      if (Math.abs(x) > 2 && Math.abs(y) > 2) {
        next.style.removeProperty("--selection-from");
        continue;
      }
      next.style.setProperty("--selection-from", `translate(${x}px, ${y}px) scaleX(${from.width / to.width})`);
    }
  });
  observer.observe(document.body, { subtree: true, attributeOldValue: true, attributeFilter: ["aria-current", "aria-pressed", "aria-selected"] });
  return () => observer.disconnect();
}
