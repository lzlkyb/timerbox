import { beforeEach, describe, expect, it, vi } from "vitest";
import { clearLocalPreferences, clearSafeHistory, loadLocalPreferences, loadSafeHistory, saveLocalPreferences, saveSafeHistoryEntry, subscribeLocalAgentStorage } from "./localPreferences";
import { canShowReminder, clearReminderRecords, isDoNotDisturb, loadReminderRecords, markReminderShown, reminderEventId, snoozeReminder } from "./companionReminders";

beforeEach(() => { localStorage.clear(); });

describe("local companion privacy", () => {
  it("keeps send permission and proactive reminders off by default and independently editable", () => {
    expect(loadLocalPreferences()).toMatchObject({ allowSend: false, proactiveReminders: false });
    saveLocalPreferences({ proactiveReminders: true });
    expect(loadLocalPreferences()).toMatchObject({ allowSend: false, proactiveReminders: true });
    saveLocalPreferences({ allowSend: true });
    expect(loadLocalPreferences()).toMatchObject({ allowSend: true, proactiveReminders: true });
    clearLocalPreferences();
    expect(loadLocalPreferences().allowSend).toBe(false);
  });

  it("stores only fixed history descriptions and enums, prunes seven-day entries, and caps at 100", () => {
    const now = 10 * 86400000;
    const storage = localStorage;
    storage.setItem("timerbox.agent.safe-history.v1", JSON.stringify([{ at: now - 8 * 86400000, operation: "secret task", tool: "task.run", outcome: "success" }]));
    for (let i = 0; i < 101; i++) saveSafeHistoryEntry({ at: now + i, tool: "task.run", outcome: "success" }, storage, now + i);
    const rows = loadSafeHistory(storage, now + 100);
    expect(rows).toHaveLength(100);
    expect(rows[0].operation).toBe("Assistant operation");
    saveSafeHistoryEntry({ at: now + 101, tool: "task.run", outcome: "success" }, storage, now + 101);
    const serialized = storage.getItem("timerbox.agent.safe-history.v1") ?? "";
    expect(serialized).not.toContain("secret task");
    expect(serialized).not.toContain("raw");
    clearSafeHistory(storage);
    expect(loadSafeHistory(storage)).toEqual([]);
  });

  it("notifies same-tab subscribers on saves and clears", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeLocalAgentStorage(listener);
    saveLocalPreferences({ proactiveReminders: true });
    expect(listener).toHaveBeenCalledWith("timerbox.agent.local-preferences.v1");
    unsubscribe();
    clearLocalPreferences();
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("deduplicates reminders, supports snooze, and observes overnight do-not-disturb", () => {
    const id = reminderEventId("pending business event");
    saveLocalPreferences({ proactiveReminders: true, doNotDisturb: { enabled: false, startHour: 22, endHour: 8 } });
    expect(canShowReminder(id, 1000)).toBe(true);
    markReminderShown(id, 1000);
    expect(canShowReminder(id, 1001)).toBe(false);
    snoozeReminder(id, 5000, undefined, 1100);
    expect(canShowReminder(id, 4999)).toBe(false);
    expect(canShowReminder(id, 5000)).toBe(true);
    const overnight = { ...loadLocalPreferences(), doNotDisturb: { enabled: true, startHour: 22, endHour: 8 } };
    expect(isDoNotDisturb(new Date(2026, 0, 1, 23).getTime(), overnight)).toBe(true);
    expect(isDoNotDisturb(new Date(2026, 0, 1, 9).getTime(), overnight)).toBe(false);
    saveLocalPreferences({ proactiveReminders: false });
    expect(canShowReminder(id, 6000)).toBe(false);
    clearReminderRecords();
    expect(loadReminderRecords()).toEqual([]);
  });
});
