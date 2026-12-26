/** Local-only privacy and companion preferences. History is independent of allowSend. */
export const LOCAL_PREFERENCES_KEY = "timerbox.agent.local-preferences.v1";
export const SAFE_HISTORY_KEY = "timerbox.agent.safe-history.v1";
export const SAFE_HISTORY_LIMIT = 100;
export const SAFE_HISTORY_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;

export type LocalPreferences = {
  floatingPet?: boolean;
  petScale: 0.75 | 1 | 1.2;
  allowSend: boolean;
  proactiveReminders: boolean;
  companionMode: "quiet" | "natural" | "lively";
  autoWalk: boolean;
  fixedPosition: boolean;
  walkArea: "valley" | "window";
  sleepMinutes: 3 | 5 | 10;
  doNotDisturb: { enabled: boolean; startHour: number; endHour: number };
};
export const DEFAULT_LOCAL_PREFERENCES: Readonly<LocalPreferences> = Object.freeze({
  floatingPet: true, allowSend: false, proactiveReminders: false, companionMode: "natural", petScale: 1,
  autoWalk: true, fixedPosition: false, walkArea: "window", sleepMinutes: 5,
  doNotDisturb: Object.freeze({ enabled: false, startHour: 22, endHour: 8 }),
});
export type SafeHistoryOutcome = "success" | "failure" | "cancelled" | "blocked";
export type SafeHistoryTool = "task.create" | "task.create_checkin" | "task.update" | "task.delete" | "task.duplicate" | "task.run" | "task.run_batch" | "task.set_execution_target" | "account.set_enabled" | "cloud.sync" | "cloud.retry_credentials" | "cloud.trigger" | "settings.update" | "credential.check" | "credential.reauthorize" | "account.check" | "config.read" | "other";
export type SafeHistoryEntry = { at: number; operation: "Assistant operation"; tool: SafeHistoryTool; outcome: SafeHistoryOutcome };
type StorageLike = Pick<Storage, "getItem" | "setItem" | "removeItem">;
const safeTools = new Set<SafeHistoryTool>(["task.create", "task.create_checkin", "task.update", "task.delete", "task.duplicate", "task.run", "task.run_batch", "task.set_execution_target", "account.set_enabled", "cloud.sync", "cloud.retry_credentials", "cloud.trigger", "settings.update", "credential.check", "credential.reauthorize", "account.check", "config.read", "other"]);
const safeOutcomes = new Set<SafeHistoryOutcome>(["success", "failure", "cancelled", "blocked"]);

function storageOrNull(storage?: StorageLike): StorageLike | null {
  if (storage) return storage;
  try { return typeof localStorage === "undefined" ? null : localStorage; } catch { return null; }
}
function notify(key: string) {
  if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent("timerbox:local-agent-storage", { detail: { key } }));
}
function parsePrefs(raw: string | null): LocalPreferences {
  if (!raw) return { ...DEFAULT_LOCAL_PREFERENCES, doNotDisturb: { ...DEFAULT_LOCAL_PREFERENCES.doNotDisturb } };
  try {
    const value = JSON.parse(raw) as Partial<LocalPreferences>;
    const dnd = value.doNotDisturb;
    return {
      // 旧版只在开启时写入 true，已有偏好且缺少此字段时保留原来的关闭状态。
      floatingPet: value.floatingPet === true,
      petScale: value.petScale === 0.75 || value.petScale === 1.2 ? value.petScale : 1,
      companionMode: value.companionMode === "quiet" || value.companionMode === "lively" ? value.companionMode : "natural",
      autoWalk: value.autoWalk !== false,
      fixedPosition: value.fixedPosition === true,
      walkArea: value.walkArea === "valley" ? "valley" : "window",
      sleepMinutes: value.sleepMinutes === 3 || value.sleepMinutes === 10 ? value.sleepMinutes : 5,
      allowSend: value.allowSend === true, proactiveReminders: value.proactiveReminders === true,
      doNotDisturb: { enabled: dnd?.enabled === true, startHour: validHour(dnd?.startHour, 22), endHour: validHour(dnd?.endHour, 8) },
    };
  } catch { return { ...DEFAULT_LOCAL_PREFERENCES, doNotDisturb: { ...DEFAULT_LOCAL_PREFERENCES.doNotDisturb } }; }
}
function validHour(value: unknown, fallback: number) { return Number.isInteger(value) && Number(value) >= 0 && Number(value) <= 23 ? Number(value) : fallback; }
export function loadLocalPreferences(storage?: StorageLike): LocalPreferences {
  try { return parsePrefs(storageOrNull(storage)?.getItem(LOCAL_PREFERENCES_KEY) ?? null); } catch { return parsePrefs(null); }
}
export function saveLocalPreferences(patch: Partial<LocalPreferences>, storage?: StorageLike): LocalPreferences {
  const current = loadLocalPreferences(storage);
  const dnd = patch.doNotDisturb;
  const next: LocalPreferences = {
    floatingPet: patch.floatingPet ?? current.floatingPet,
    petScale: patch.petScale ?? current.petScale,
    allowSend: patch.allowSend ?? current.allowSend,
    proactiveReminders: patch.proactiveReminders ?? current.proactiveReminders,
    autoWalk: patch.autoWalk ?? current.autoWalk,
    fixedPosition: patch.fixedPosition ?? current.fixedPosition,
    walkArea: patch.walkArea ?? current.walkArea,
    sleepMinutes: patch.sleepMinutes ?? current.sleepMinutes,
    companionMode: patch.companionMode ?? current.companionMode,
    doNotDisturb: dnd ? { enabled: dnd.enabled === true, startHour: validHour(dnd.startHour, current.doNotDisturb.startHour), endHour: validHour(dnd.endHour, current.doNotDisturb.endHour) } : current.doNotDisturb,
  };
  try { storageOrNull(storage)?.setItem(LOCAL_PREFERENCES_KEY, JSON.stringify(next)); notify(LOCAL_PREFERENCES_KEY); } catch { /* unavailable storage keeps the returned in-memory value usable */ }
  return next;
}
export function clearLocalPreferences(storage?: StorageLike) {
  try { storageOrNull(storage)?.removeItem(LOCAL_PREFERENCES_KEY); notify(LOCAL_PREFERENCES_KEY); } catch { /* storage can be disabled */ }
}

/** Accepts only fixed descriptors; arbitrary labels, prompts, replies and task names are discarded. */
function sanitizeHistory(value: unknown, now: number): SafeHistoryEntry[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item): SafeHistoryEntry[] => {
    if (!item || typeof item !== "object") return [];
    const row = item as Record<string, unknown>;
    if (typeof row.at !== "number" || !Number.isFinite(row.at) || row.at > now || now - row.at > SAFE_HISTORY_MAX_AGE_MS) return [];
    return [{ at: row.at, operation: "Assistant operation", tool: safeTools.has(row.tool as SafeHistoryTool) ? row.tool as SafeHistoryTool : "other", outcome: safeOutcomes.has(row.outcome as SafeHistoryOutcome) ? row.outcome as SafeHistoryOutcome : "blocked" }];
  }).sort((a, b) => a.at - b.at).slice(-SAFE_HISTORY_LIMIT);
}
export function loadSafeHistory(storage?: StorageLike, now = Date.now()): SafeHistoryEntry[] {
  try { return sanitizeHistory(JSON.parse(storageOrNull(storage)?.getItem(SAFE_HISTORY_KEY) ?? "[]"), now); } catch { return []; }
}
export function saveSafeHistoryEntry(entry: Pick<SafeHistoryEntry, "at" | "tool" | "outcome">, storage?: StorageLike, now = Date.now()): SafeHistoryEntry[] {
  const rows = sanitizeHistory([...loadSafeHistory(storage, now), entry], now);
  try { storageOrNull(storage)?.setItem(SAFE_HISTORY_KEY, JSON.stringify(rows)); notify(SAFE_HISTORY_KEY); } catch { /* private mode / storage quota */ }
  return rows;
}
export function clearSafeHistory(storage?: StorageLike) {
  try { storageOrNull(storage)?.removeItem(SAFE_HISTORY_KEY); notify(SAFE_HISTORY_KEY); } catch { /* storage can be disabled */ }
}
export function subscribeLocalAgentStorage(listener: (key: string) => void) {
  if (typeof window === "undefined") return () => undefined;
  const onStorage = (event: StorageEvent) => { if (event.key === LOCAL_PREFERENCES_KEY || event.key === SAFE_HISTORY_KEY) listener(event.key); };
  const onLocal = (event: Event) => listener((event as CustomEvent<{ key: string }>).detail.key);
  window.addEventListener("storage", onStorage); window.addEventListener("timerbox:local-agent-storage", onLocal);
  return () => { window.removeEventListener("storage", onStorage); window.removeEventListener("timerbox:local-agent-storage", onLocal); };
}
