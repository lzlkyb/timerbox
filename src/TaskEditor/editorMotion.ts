import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { animateUI } from "../motion";

const depth = { catalog: 0, quick: 0, edit: 1, settings: 2, preview: 3 };
type Screen = keyof typeof depth;
const fields = {
  name: ".drawer-name",
  alias: 'input[name="alias"]',
  account: ".account-pick input",
  stagger: ".create-stagger input",
  week: ".week-picker button",
  time: ".create-time [aria-invalid=true]",
  step: ".create-targets [aria-invalid=true], .zepp-fields input:is([aria-invalid=true],.is-error)",
};
export type EditorField = keyof typeof fields;

export function useEditorMotion(box: RefObject<HTMLElement | null>, screen: Screen | null) {
  const previous = useRef(screen);
  useLayoutEffect(() => {
    const from = previous.current;
    previous.current = screen;
    // 只动切换后的面板。保留表单节点、授权输入和预览中的玥玥。
    if (!from || !screen || from === screen || !box.current) return;
    const target = screen === "catalog" ? ".ed-catalog" : screen === "preview" ? ".ed-preview" : ".ed-body";
    animateUI(box.current.querySelector(target), [
      { opacity: .55, translate: depth[screen] > depth[from] ? "12px 0" : "-12px 0" },
      { opacity: 1, translate: "0 0" },
    ]);
  }, [box, screen]);

  const hasPreview = screen === "edit" || screen === "settings" || screen === "preview";
  useLayoutEffect(() => {
    const details = hasPreview && box.current?.querySelector(".ed-details");
    if (!details) return;
    // 预览会合并时点、折算步数。只有实际展示的结果变动才反馈，连续输入不重播整个面板。
    const observer = new MutationObserver(() => {
      animateUI(details, [{ backgroundColor: "var(--accent-soft)" }, { backgroundColor: "transparent" }], 320);
    });
    observer.observe(details, { childList: true, characterData: true, subtree: true });
    return () => observer.disconnect();
  }, [box, hasPreview]);

  // 提交时可能还在预览或离开确认层。等待编辑区重新可见再回焦，不靠动画计时。
  const [invalid, requestFocus] = useState<EditorField | null>(null);
  useLayoutEffect(() => {
    const root = box.current;
    if (!invalid || !root) return;
    requestFocus(null);
    let field = root.querySelector<HTMLElement>(fields[invalid]);
    if (!field && invalid === "time") field = root.querySelector(".create-time .ed-link");
    if (!field && invalid === "step") {
      field = root.querySelector('.create-targets.is-error input, .step-inc-row input, .step-seg-row input, .step-errors');
      if (field?.matches(".step-errors")) field.tabIndex = -1;
    }
    const details = field?.closest("details");
    if (details) details.open = true;
    focusEditorField(field);
  }, [box, invalid]);
  return requestFocus;
}

export function focusEditorField(field: HTMLElement | null) {
  if (!field) return;
  field.focus({ preventScroll: true });
  field.scrollIntoView?.({ block: "nearest" });
  animateUI(field, [{ backgroundColor: "var(--warn-soft)" }, {}], 320);
}
