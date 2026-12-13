import { CHANGELOG, type ChangelogEntry } from "./changelog.generated";

/** 上次看过更新历史的版本。打包进客户端的历史不会变，只记版本就够 */
const SEEN_KEY = "timerbox.changelog.seen";

/** 语义版本比较：a 比 b 新返回正数，相等返回 0。只认 x.y.z，认不出的一律当旧。 */
export function compareVersion(a: string, b: string): number {
  const parse = (version: string) => version.split(".").map((part) => Number(part) || 0);
  const left = parse(a);
  const right = parse(b);
  for (let i = 0; i < 3; i += 1) {
    const diff = (left[i] ?? 0) - (right[i] ?? 0);
    if (diff) return diff;
  }
  return 0;
}

/** 最新的已发布版本；CHANGELOG 为空时是空串 */
export function latestVersion(): string {
  return CHANGELOG[0]?.version ?? "";
}

function readSeen(): string {
  try {
    return localStorage.getItem(SEEN_KEY) ?? "";
  } catch {
    // 隐私模式下 localStorage 会抛：当作没看过，红点还在，不影响任何功能
    return "";
  }
}

export function markSeen(version = latestVersion()): void {
  try {
    localStorage.setItem(SEEN_KEY, version);
  } catch {
    /* 同上，记不住就下次再提示一遍 */
  }
}

/** 看过之后又出了的版本，新的在前。 */
export function unreadEntries(seen = readSeen(), entries: ChangelogEntry[] = CHANGELOG): ChangelogEntry[] {
  // 从没看过（首次安装）不算未读：一进来就挂个红点，用户会以为是故障
  if (!seen) return [];
  return entries.filter((entry) => compareVersion(entry.version, seen) > 0);
}

/** 未读条目数。按条数而不是按版本数，是因为「3 项新更新」比「1 个新版本」具体。 */
export function unreadCount(seen = readSeen(), entries: ChangelogEntry[] = CHANGELOG): number {
  return unreadEntries(seen, entries).reduce((sum, entry) => sum + entry.items.length, 0);
}

/**
 * 从 `from`（不含）到 `to`（含）之间发布过的版本，新的在前。
 * 更新弹框用它把「用户这一跳跨过的所有版本」都列出来——
 * 否则从 0.2.2 直接升到 0.4.0 的人永远不知道 0.3.x 修了什么。
 */
export function versionsBetween(
  from: string,
  to: string,
  entries: ChangelogEntry[] = CHANGELOG,
): ChangelogEntry[] {
  if (!from || !to || compareVersion(to, from) <= 0) return [];
  return entries.filter(
    (entry) => compareVersion(entry.version, from) > 0 && compareVersion(entry.version, to) <= 0,
  );
}
