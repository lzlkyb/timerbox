import { useEffect, useRef, type RefObject } from "react";

/**
 * 弹窗打开期间的键盘与焦点约定（更新弹窗、新建任务弹窗共用）：
 * - Escape 关闭，`blocked`（提交中 / 安装中）时忽略
 * - Tab 在卡片内循环，焦点不在卡片里时拉回第一个可聚焦元素
 * - 打开时焦点落到卡片上，关闭后还给原来的元素
 *
 * effect 只在 active 切换时挂卸：`blocked` 一变就重新抢焦点会把用户正在点的控件顶掉。
 */
export function useModalFocus<T extends HTMLElement>(
  cardRef: RefObject<T | null>,
  onDismiss: () => void,
  blocked: boolean,
  active: boolean,
) {
  const blockedRef = useRef(blocked);
  blockedRef.current = blocked;
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useEffect(() => {
    if (!active) return;
    const previous = document.activeElement as HTMLElement | null;
    const card = cardRef.current;
    card?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (!blockedRef.current) {
          e.preventDefault();
          dismissRef.current();
        }
        return;
      }
      if (e.key !== "Tab" || !card) return;
      const focusable = Array.from(
        card.querySelectorAll<HTMLElement>(
          'a[href], summary, button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((el) => el.getClientRects().length > 0);
      if (focusable.length === 0) {
        e.preventDefault();
        card.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const current = document.activeElement as HTMLElement | null;
      if (e.shiftKey) {
        if (current === card || current === first || !card.contains(current)) {
          e.preventDefault();
          last.focus();
        }
      } else if (current === last || !card.contains(current)) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      previous?.focus?.();
    };
    // cardRef 稳定；只在 active 切换时重挂
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);
}
