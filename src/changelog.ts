import { CHANGELOG, type ChangelogEntry, type ChangelogItem } from "./changelog.generated";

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

/**
 * 各分类的条数，按首次出现的顺序。给更新弹框顶部那行统计徽章用。
 *
 * 顺序不去排序：CHANGELOG 里写在前面的分类本来就是作者认为更该先说的
 * （一般是「新增」在前、「修复」在后），自作主张按拼音或数量重排会让
 * 徽章顺序和下面条目的顺序对不上。
 */
export function categoryCounts(entries: ChangelogEntry[]): { label: string; count: number }[] {
  const counts: { label: string; count: number }[] = [];
  for (const entry of entries) {
    for (const item of entry.items) {
      const existing = counts.find((row) => row.label === item.category);
      if (existing) existing.count += 1;
      else counts.push({ label: item.category, count: 1 });
    }
  }
  return counts;
}

/**
 * 分类的重要度，越靠前越该在「升级亮点」里露脸。
 *
 * 这是「值不值得先看」而非「谁更严重」：安全和新增会改变用户能做什么，
 * 修复和优化只是把已有的事做对，本来就不该抢在最前面。
 * 认不出的分类排在最后，但不会因此被丢掉——只是不优先。
 */
const CATEGORY_RANK = ["安全", "新增", "变更", "修复", "优化", "改进"];

function rankOf(category: string): number {
  const index = CATEGORY_RANK.indexOf(category);
  return index < 0 ? CATEGORY_RANK.length : index;
}

/**
 * 跨版本升级时挑几条「值得期待的变化」。
 *
 * 规则要能讲清楚，否则用户看到的三条就是随机的：
 * - **每个版本最多取一条**：升 5 个版本却看到 3 条全来自最新那版，
 *   等于没聚合；这条保证覆盖到不同的版本。
 * - 版本之间按新→旧取，版本内部按 {@link CATEGORY_RANK} 取最靠前的分类。
 *
 * 版本只有一条时不值得单开一块——那是「这次改了什么」，正文里已经写了。
 */
export function highlights(
  entries: ChangelogEntry[],
  limit = 3,
): { version: string; item: ChangelogItem }[] {
  const picked: { version: string; item: ChangelogItem }[] = [];
  for (const entry of entries) {
    // entries 已是新→旧；同一版内不能就地 sort 原数组，会改到 CHANGELOG 本体
    const best = entry.items.reduce<ChangelogItem | null>((top, item) => {
      if (!top) return item;
      return rankOf(item.category) < rankOf(top.category) ? item : top;
    }, null);
    if (best) picked.push({ version: entry.version, item: best });
    if (picked.length >= limit) break;
  }
  return picked;
}
