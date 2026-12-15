import { memo, useId, useState, type ReactNode } from "react";
import { ChevronDown, Sparkles } from "lucide-react";
import ChangelogView from "./ChangelogView";
import UpdateNotes from "./UpdateNotes";
import { categoryCounts, highlights, versionsBetween } from "./changelog";
import type { UpdateInfo } from "./api";

interface Props {
  info: UpdateInfo;
  expanded?: boolean;
}

/** 分类的色调要和 UpdateNotes 里的保持一致，否则同一个「新增」两处颜色不同 */
const TONE: Record<string, string> = {
  新增: "add",
  修复: "fix",
  变更: "change",
  优化: "tune",
  改进: "tune",
  安全: "safe",
};

/**
 * 折叠区。跨版本时用户先看的是目标版，历史默认收起。
 *
 * 收起时**不挂载**内容：一次跨十个版本，每个版本的条目都建一遍 DOM
 * 是白花的开销，而且弹框本来就窄。点开才渲染。
 */
function Fold({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className="rn-fold">
      <button
        type="button"
        className="rn-fold-toggle"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((value) => !value)}
      >
        <span>{label}</span>
        <span className="rn-fold-action">
          {open ? "收起" : "展开"}
          <ChevronDown size={13} className={open ? "flip" : undefined} aria-hidden="true" />
        </span>
      </button>
      <div id={id} hidden={!open} className="rn-fold-body">
        {open ? children : null}
      </div>
    </div>
  );
}

/**
 * 更新弹框里的「这次到底改了什么」。
 *
 * 只显示目标版是不够的：用户从 0.2.2 直接升到 0.4.0 时，0.3.x 修过的东西他永远不会知道。
 * 这里把「当前版本 → 目标版本」之间发布过的每个版本都列出来。
 *
 * 目标版优先用清单里的正文（`body`）——那是发版那一刻从 CHANGELOG 抽的，
 * 万一发布后又更正过，以服务器上的为准；更早的版本只能从包内 CHANGELOG 取。
 */
function ReleaseNotes({ info, expanded = true }: Props) {
  const crossed = versionsBetween(info.currentVersion, info.version);
  const target = crossed.find((entry) => entry.version === info.version);
  // 严格早于目标版的那几个「被跳过的版本」
  const older = crossed.filter((entry) => entry.version !== info.version);
  const hasBody = Boolean(info.body?.trim());

  if (!hasBody && crossed.length === 0) {
    return info.currentVersion === info.version ? null : <p className="muted">本次更新暂无说明。</p>;
  }

  const counts = categoryCounts(crossed);
  const total = counts.reduce((sum, row) => sum + row.count, 0);
  // 只有一个版本时不必「精选」：那 3 条本来就在下面的正文里，重复一遍是噪音
  const picks = crossed.length > 1 ? highlights(crossed, 3) : [];

  return (
    <div className="release-notes">
      {hasBody ? (
        <UpdateNotes body={info.body!} expanded={expanded} />
      ) : target ? (
        <ChangelogView entries={[target]} limit={1} />
      ) : <p className="muted">本次更新暂无说明。</p>}

      {crossed.length > 1 && total > 0 ? (
        <div className="rn-stats">
          <span className="rn-stats-total">
            {crossed.length} 个版本共 {total} 条更新
          </span>
          {counts.map((row) => (
            <span className="rn-chip" key={row.label}>
              <i className={`rn-dot tone-${TONE[row.label] ?? "other"}`} aria-hidden="true" />
              {row.label}
              <b>{row.count}</b>
            </span>
          ))}
        </div>
      ) : null}

      {expanded && picks.length >= 2 ? (
        <section className="rn-highlights" aria-label="升级亮点">
          <div className="rn-hl-head">
            <Sparkles size={14} aria-hidden="true" />
            <h4>跨版本亮点</h4>
            <span className="rn-hl-count">精选 {picks.length} 项</span>
          </div>
          <ul>
            {picks.map(({ version, item }) => (
              <li key={`${version}-${item.text}`}>
                <strong>{item.title || item.text}</strong>
                {item.title ? <p>{item.text}</p> : null}
                <span className="rn-hl-from">来自 v{version}</span>
              </li>
            ))}
          </ul>
        </section>
      ) : null}

      {older.length > 0 ? (
        <Fold label={`这次还跨过了 ${older.length} 个版本`}>
          <ChangelogView entries={older} limit={older.length} />
        </Fold>
      ) : null}
    </div>
  );
}

export default memo(ReleaseNotes);
