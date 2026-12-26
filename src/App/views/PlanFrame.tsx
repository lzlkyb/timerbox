import { Component, createRef, type ReactNode } from "react";
import { animateUI, motionAllowed } from "../../motion";
import { cloudVerdict, type cloudProgress, type CloudRun } from "../../planState";

interface Row {
  key: string;
  enabled: boolean;
  next?: string | number | null;
  cloud?: ReturnType<typeof cloudProgress>;
  run?: CloudRun;
}

interface Props {
  active: boolean;
  mode: "plan" | "compact" | "replay";
  tasks: readonly { id: string }[];
  filter: string;
  search: string;
  rows: Row[];
  children: ReactNode;
}

export function highlightTask(row: Element, color = "var(--accent-soft)") {
  animateUI(row.querySelector(".task-head"), [{ backgroundColor: color }, { backgroundColor: color, offset: .25 }, {}], 800);
}

const enter = [{ opacity: .55, transform: "translateY(4px)" }, { opacity: 1, transform: "none" }];

function updateRow(el: HTMLElement, before: Row, row: Row) {
  if (before.enabled !== row.enabled || (row.enabled && before.next !== row.next)) {
    animateUI(el.querySelector(".task-meta strong"), enter, 320);
  }
  const info = row.cloud;
  if (!info?.label || (before.cloud?.at === info.at && before.cloud?.label === info.label && before.run?.id === row.run?.id)) return;
  animateUI(el.querySelector(".task-result strong"), enter);
  // 提交成功和作业结束都不能代替实际执行回执。
  const run = row.run;
  if (info.busy || !run || run.created_at !== info.at ||
    (run.id === before.run?.id && run.outcome === before.run.outcome)) return;
  if (info.attention) highlightTask(el, "var(--warn-soft)");
  else if (cloudVerdict(run)) {
    highlightTask(el, "var(--ok-soft)");
  }
}

// 只保留已卸载的行头做退场，不保留任务组件、编辑器、回执或可操作的副本。
function exitRow(head: Element, height: number, list: Element, next: Element | null) {
  const exit = document.createElement("div");
  exit.className = "task-exit";
  exit.inert = true;
  exit.setAttribute("aria-hidden", "true");
  exit.style.overflow = "hidden";
  exit.append(head);
  list.insertBefore(exit, next);
  const animation = animateUI(exit, [{ height: height + "px", opacity: 1 }, { height: "0px", opacity: 0 }], 140);
  const remove = () => exit.remove();
  if (animation) void animation.finished.then(remove, remove);
  else remove();
}

interface Snapshot {
  height?: number;
  positions?: Map<HTMLElement, { top: number; height: number }>;
}

// React 改写 DOM 前采样真实高度。不同宽度、玥玥尺寸和多排时点都不能用固定高度推算。
export default class PlanFrame extends Component<Props, object, Snapshot | null> {
  private frame = createRef<HTMLElement>();
  private resize?: Animation;

  getSnapshotBeforeUpdate(prev: Props): Snapshot | null {
    if (!this.props.active || !prev.active || !motionAllowed()) return null;
    const root = this.frame.current!;
    const snapshot: Snapshot = {};
    if (prev.mode !== this.props.mode) snapshot.height = root.querySelector(".schedule-board")?.getBoundingClientRect().height;
    const { rows, filter, search } = this.props;
    if (filter === prev.filter && search === prev.search &&
      (rows.length !== prev.rows.length || rows.some((row, i) => row.key !== prev.rows[i].key))) {
      const list = root.querySelector(".task-list")!;
      const top = list.getBoundingClientRect().top;
      snapshot.positions = new Map(Array.from(list.querySelectorAll<HTMLElement>(":scope > .task"), el => {
        const rect = el.getBoundingClientRect();
        return [el, { top: rect.top - top, height: el.firstElementChild!.getBoundingClientRect().height }];
      }));
    }
    return snapshot;
  }

  componentDidUpdate(prev: Props, _state: object, snapshot: Snapshot | null) {
    if (!snapshot) return;
    const root = this.frame.current!;
    if (snapshot.height) {
      // 快速反向切换从眼下的中间帧继续，先撤掉旧约束再量目标高度。
      this.resize?.cancel();
      const board = root.querySelector(".schedule-board");
      const target = board?.getBoundingClientRect().height;
      if (target && target !== snapshot.height) {
        this.resize = animateUI(board, [snapshot.height, target].map(height => ({ height: height + "px", minHeight: 0 })), 200);
        // 展开时人物已切到大尺寸，避免在卡片尚未到位时压住下方筛选栏。
        if (target > snapshot.height) {
          animateUI(root.querySelector(".schedule-pet-anchor"), [{ overflow: "clip" }, { overflow: "clip" }], 200);
        }
      }
    }
    const { rows, filter, search, tasks } = this.props;
    const { positions } = snapshot;
    const filtering = filter !== prev.filter || search !== prev.search;
    if (!filtering && !positions && rows.every((row, i) => {
      const old = prev.rows[i];
      return row.enabled === old.enabled && row.next === old.next &&
        row.cloud?.label === old.cloud?.label && row.cloud?.at === old.cloud?.at && row.run?.id === old.run?.id;
    })) return;
    const list = root.querySelector(".task-list")!;
    if (filtering || positions) list.querySelectorAll(":scope > .task-exit").forEach(el => el.remove());
    if (filtering && (rows.length !== prev.rows.length || rows.some((row, i) => row.key !== prev.rows[i].key))) {
      animateUI(list, enter);
    }
    const elements = list.querySelectorAll<HTMLElement>(":scope > .task");
    const before = new Map(prev.rows.map(row => [row.key, row]));
    rows.forEach((row, i) => {
      const old = before.get(row.key);
      if (old) updateRow(elements[i], old, row);
    });
    if (!positions) return;
    const ids = new Set(tasks.map(task => task.id));
    const oldIds = new Set(prev.tasks.map(task => task.id));
    const top = list.getBoundingClientRect().top;
    const moves = Array.from(elements, el => {
      const rect = el.getBoundingClientRect();
      return { el, height: rect.height, delta: (positions.get(el)?.top ?? 0) - (rect.top - top) };
    });
    const reorder = positions.size === moves.length && moves.every(({ el }) => positions.has(el));
    for (const [el, { height, top: oldTop }] of positions) {
      if (el.isConnected || !el.dataset.taskId || ids.has(el.dataset.taskId)) continue;
      const next = moves.find(({ el: other }) => (positions.get(other)?.top ?? -1) > oldTop)?.el
        ?? list.querySelector(".empty,.orphan-list");
      if (el.firstElementChild) exitRow(el.firstElementChild, height, list, next);
    }
    for (const { el, delta, height } of moves) {
      if (!positions.has(el)) {
        animateUI(el, [{ height: "0px", opacity: 0, overflow: "hidden" },
          { height: height + "px", opacity: 1, overflow: "hidden" }], 200);
        if (el.dataset.taskId && !oldIds.has(el.dataset.taskId)) highlightTask(el);
      } else if (delta && reorder) {
        animateUI(el, [{ transform: "translateY(" + delta + "px)" }, { transform: "none" }]);
      }
    }
  }

  render() {
    return <section ref={this.frame} id="view-plan" hidden={!this.props.active} aria-labelledby="plan-heading">
      {this.props.children}
    </section>;
  }
}
