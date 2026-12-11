import type { ReactNode } from "react";

type NoteBlock =
  | { type: "summary"; text: string }
  | { type: "cat"; label: string; items: string[] };

/** `**粗体**` → strong；其余保持纯文本。 */
function renderBold(text: string): ReactNode {
  return text.split(/(\*\*[^*]+\*\*)/g).map((part, i) =>
    part.startsWith("**") && part.endsWith("**") ? (
      <strong key={i}>{part.slice(2, -2)}</strong>
    ) : (
      part
    )
  );
}

/**
 * 把发布说明拆成「摘要 + 分类条目」。
 *
 * 发版脚本会从 CHANGELOG 抽 `### 更新摘要` / `### 新增` 这类小节；没按格式写时
 * 退化成「整段当摘要 + 行列表」，不能因为格式变化就把 notes 渲染成空白。
 */
export function parseReleaseNotes(body: string): NoteBlock[] {
  const blocks: NoteBlock[] = [];
  let current: Extract<NoteBlock, { type: "cat" }> | null = null;
  let pendingSummary = false;
  let loose: string[] = [];

  for (const raw of body.split("\n")) {
    const line = raw.trimEnd();
    if (!line.trim()) continue;

    const heading = line.match(/^###\s+(.+)$/);
    if (heading) {
      const label = heading[1].trim();
      if (label === "更新摘要" || label === "Highlights") {
        pendingSummary = true;
        current = null;
      } else {
        // 摘要小节没有正文就直接进了分类：不能让下一行条目被误当成摘要。
        pendingSummary = false;
        current = { type: "cat", label, items: [] };
        blocks.push(current);
      }
      continue;
    }
    if (pendingSummary) {
      blocks.push({ type: "summary", text: line.replace(/^[-*]\s+/, "") });
      pendingSummary = false;
      continue;
    }
    const item = line.match(/^\s*[-*]\s+(.*)$/);
    if (item && current) {
      current.items.push(item[1]);
    } else if (!current && item) {
      loose.push(item[1]);
    } else if (!current && blocks.length === 0 && !line.startsWith("#")) {
      loose.push(line);
    }
  }

  if (loose.length && !blocks.some((b) => b.type === "summary")) {
    blocks.unshift({ type: "summary", text: loose.join(" ") });
  }
  return blocks;
}

export default function UpdateNotes({ body }: { body: string | null | undefined }) {
  if (!body || !body.trim()) {
    return <p className="muted update-notes-empty">本次更新暂无说明。</p>;
  }
  const blocks = parseReleaseNotes(body);
  if (blocks.length === 0) {
    return <pre className="update-notes">{body}</pre>;
  }
  return (
    <div className="update-notes-view">
      {blocks.map((block, i) =>
        block.type === "summary" ? (
          <div className="notes-summary" key={`s-${i}`}>
            <span className="notes-summary-label">本次更新</span>
            <p>{renderBold(block.text)}</p>
          </div>
        ) : (
          <div className="notes-cat" key={`c-${i}`}>
            <div className="notes-cat-title">{block.label}</div>
            <ul>
              {block.items.map((item, j) => (
                <li key={j}>{renderBold(item)}</li>
              ))}
            </ul>
          </div>
        )
      )}
    </div>
  );
}
