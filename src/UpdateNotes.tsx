import type { ReactNode } from "react";
import { ChevronDown } from "lucide-react";

type NoteBlock =
  | { type: "summary"; text: string }
  | { type: "cat"; label: string; items: string[] };

const tones: Record<string, string> = {
  新增: "add", 修复: "fix", 变更: "change", 优化: "tune", 改进: "tune", 安全: "safe",
};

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

export function noteCount(body?: string | null) {
  return parseReleaseNotes(body ?? "").reduce((n, b) => n + (b.type === "cat" ? b.items.length : 0), 0);
}

export default function UpdateNotes({ body, expanded = true }: { body: string; expanded?: boolean }) {
  const blocks = parseReleaseNotes(body);
  const rows = blocks.flatMap(block => block.type === "cat"
    ? block.items.map(text => ({ label: block.label, text })) : []);
  const summaries = blocks.filter(block => block.type === "summary");
  if (!rows.length && !summaries.length) return <pre className="update-notes">{body}</pre>;
  return (
    <div className="update-notes-view">
      {summaries.map(({ text }, i) => <p key={i}>{renderBold(text)}</p>)}
      {rows.length > 0 && (
        <details key={String(expanded)} open={expanded}>
          <summary>本次更新<span><ChevronDown size={13} aria-hidden="true" /></span></summary>
          <ul className="notes-list">
            {rows.map(({ label, text }, i) => (
              <li key={i}>
                <span className={"notes-label tone-" + (tones[label] ?? "other")}>{label}</span>
                <span>{renderBold(text)}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}
