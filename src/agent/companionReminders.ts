import { loadLocalPreferences, type LocalPreferences } from "./localPreferences";

export const REMINDER_STATE_KEY = "timerbox.agent.reminders.v1";
export type ReminderRecord = { eventId: string; lastShownAt: number; snoozeUntil: number };
type StorageLike = Pick<Storage, "getItem" | "setItem" | "removeItem">;
function storageOrNull(storage?: StorageLike): StorageLike | null {
  try { return storage ?? (typeof localStorage === "undefined" ? null : localStorage); } catch { return null; }
}
function emit() {
  if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent("timerbox:local-agent-storage", { detail: { key: REMINDER_STATE_KEY } }));
}
function clean(raw: unknown, now: number): ReminderRecord[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((value): ReminderRecord[] => {
    if (!value || typeof value !== "object") return [];
    const row = value as Partial<ReminderRecord> & { eventId?: unknown };
    if (typeof row.eventId !== "string" || !/^[a-f0-9]{8}$/.test(row.eventId) || typeof row.lastShownAt !== "number" || now - row.lastShownAt > 7 * 86400000 || row.lastShownAt > now) return [];
    return [{ eventId: row.eventId, lastShownAt: row.lastShownAt, snoozeUntil: typeof row.snoozeUntil === "number" && Number.isFinite(row.snoozeUntil) ? row.snoozeUntil : 0 }];
  }).slice(-100);
}
export function reminderEventId(ephemeralBusinessEvent: string): string {
  // Persist only a short fingerprint so business labels and task names never reach storage.
  let hash = 2166136261;
  for (let i = 0; i < ephemeralBusinessEvent.length; i++) hash = Math.imul(hash ^ ephemeralBusinessEvent.charCodeAt(i), 16777619);
  return (hash >>> 0).toString(16).padStart(8, "0");
}
export function loadReminderRecords(storage?: StorageLike, now = Date.now()): ReminderRecord[] {
  try { return clean(JSON.parse(storageOrNull(storage)?.getItem(REMINDER_STATE_KEY) ?? "[]"), now); } catch { return []; }
}
export function isDoNotDisturb(now: number, prefs: LocalPreferences = loadLocalPreferences()): boolean {
  const dnd = prefs.doNotDisturb;
  if (!dnd.enabled) return false;
  const hour = new Date(now).getHours();
  return dnd.startHour === dnd.endHour || (dnd.startHour < dnd.endHour ? hour >= dnd.startHour && hour < dnd.endHour : hour >= dnd.startHour || hour < dnd.endHour);
}
export function canShowReminder(eventId: string, now: number, storage?: StorageLike): boolean {
  if (!loadLocalPreferences(storage).proactiveReminders || isDoNotDisturb(now, loadLocalPreferences(storage))) return false;
  const row = loadReminderRecords(storage, now).find(item => item.eventId === eventId);
  return !row || (row.snoozeUntil > 0 && now >= row.snoozeUntil);
}
export function markReminderShown(eventId: string, now: number, storage?: StorageLike): ReminderRecord[] {
  const rows = loadReminderRecords(storage, now).filter(item => item.eventId !== eventId);
  rows.push({ eventId, lastShownAt: now, snoozeUntil: 0 });
  try { storageOrNull(storage)?.setItem(REMINDER_STATE_KEY, JSON.stringify(rows.slice(-100))); emit(); } catch { /* reminder still works for this render */ }
  return rows.slice(-100);
}
export function snoozeReminder(eventId: string, until: number, storage?: StorageLike, now = Date.now()): ReminderRecord[] {
  const rows = loadReminderRecords(storage, now).filter(item => item.eventId !== eventId);
  rows.push({ eventId, lastShownAt: now, snoozeUntil: Math.max(now, until) });
  try { storageOrNull(storage)?.setItem(REMINDER_STATE_KEY, JSON.stringify(rows.slice(-100))); emit(); } catch { /* storage can be unavailable */ }
  return rows.slice(-100);
}
export function clearReminderRecords(storage?: StorageLike) {
  try { storageOrNull(storage)?.removeItem(REMINDER_STATE_KEY); emit(); } catch { /* storage can be unavailable */ }
}
