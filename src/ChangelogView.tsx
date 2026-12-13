import { useState } from "react";
import { CHANGELOG, type ChangelogEntry, type ChangelogItem } from "./changelog.generated";

interface Props {
  /** 默认是打包进来的完整历史；更新弹框会传「本次跨过的那些版本」 */
  entries?: ChangelogEntry[];
  /** 折叠时显示几个版本 */
  limit?: number;
  /** 给「滚到这里」用的锚点 */
  id?: string;
}

interface CategoryGroup {
  label: string;
  items: ChangelogItem[];
}

/** 同分类并成一段：CHANGELOG 里「修复」可能被拆成几个小节，渲染成一段更好读 */
function groupByCategory(items: ChangelogItem[]): CategoryGroup[] {
  const groups: CategoryGroup[] = [];
  for (const item of items) {
    const existing = groups.find((group) => group.label === item.category);
    if (existing) existing.items.push(item);
    else groups.push({ label: item.category, items: [item] });
  }
  return groups;
}

function Entry({ entry, latest }: { entry: ChangelogEntry; latest: boolean }) {
  const groups = groupByCategory(entry.items);
  return (
    <article className="cl-entry">
      <header className="cl-head">
        <span className="cl-version">v{entry.version}</span>
        {entry.date ? (
          <time className="cl-date" dateTime={entry.date}>
            {entry.date}
          </time>
        ) : null}
        {latest ? <span className="cl-latest">最新</span> : null}
      </header>

      {entry.summary ? <p className="cl-summary">{entry.summary}</p> : null}

      {groups.map((group) => (
        <section className="cl-group" key={group.label}>
          <h4 className="cl-group-title">{group.label}</h4>
          <ul>
            {group.items.map((item, index) => (
              <li key={index}>
                {item.title ? (
                  <>
                    <strong>{item.title}</strong>：{item.text}
                  </>
                ) : (
                  item.text
                )}
              </li>
            ))}
          </ul>
        </section>
      ))}
    </article>
  );
}

/**
 * 更新历史。数据来自打包时生成的 `changelog.generated.ts`，所以离线也能看。
 *
 * 第一个版本始终算「最新」：CHANGELOG 里最新的已发布版就是它，未发布的
 * Unreleased 段不会被收进来（生成脚本跳过）。
 */
export default function ChangelogView({ entries = CHANGELOG, limit = 3, id }: Props) {
  const [showAll, setShowAll] = useState(false);

  if (entries.length === 0) {
    return <p className="muted cl-empty">还没有更新记录。</p>;
  }

  const visible = showAll ? entries : entries.slice(0, limit);
  const hidden = entries.length - visible.length;

  return (
    <div className="changelog" id={id}>
      {visible.map((entry, index) => (
        <Entry key={entry.version} entry={entry} latest={index === 0} />
      ))}
      {hidden > 0 ? (
        <button
          type="button"
          className="btn btn-ghost btn-sm cl-more"
          onClick={() => setShowAll(true)}
        >
          查看更早的 {hidden} 个版本
        </button>
      ) : null}
    </div>
  );
}
