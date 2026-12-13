import ChangelogView from "./ChangelogView";
import UpdateNotes from "./UpdateNotes";
import { versionsBetween } from "./changelog";
import type { UpdateInfo } from "./api";

interface Props {
  info: UpdateInfo;
}

/**
 * 更新弹框里的「这一版改了什么」。
 *
 * 只显示目标版是不够的：用户从 0.2.2 直接升到 0.4.0 时，0.3.x 修过的东西他永远不会知道。
 * 这里把「当前版本 → 目标版本」之间发布过的每个版本都列出来。
 *
 * 目标版优先用清单里的正文（`body`）——那是发版那一刻从 CHANGELOG 抽的，
 * 万一发布后又更正过，以服务器上的为准；更早的版本只能从包内 CHANGELOG 取。
 */
export default function ReleaseNotes({ info }: Props) {
  const crossed = versionsBetween(info.currentVersion, info.version);
  // 严格早于目标版的那几个「被跳过的版本」
  const skipped = crossed.filter((entry) => entry.version !== info.version);
  const hasBody = Boolean(info.body?.trim());

  if (!hasBody && crossed.length === 0) return null;

  return (
    <div className="release-notes">
      {hasBody ? (
        <UpdateNotes body={info.body} />
      ) : (
        <ChangelogView entries={crossed} limit={crossed.length} />
      )}

      {hasBody && skipped.length > 0 ? (
        <>
          <p className="release-notes-more">这次还跳过了 {skipped.length} 个版本：</p>
          <ChangelogView entries={skipped} limit={skipped.length} />
        </>
      ) : null}
    </div>
  );
}
