import { useEffect, useRef, type RefObject } from "react";
import { api, type ForceUpdatePolicy, type UpdateState } from "./api";
import { compareVersion } from "./changelog";

const HOUR = 60 * 60 * 1000;
const POLICY_INTERVAL = 5 * 60 * 1000;

export function useUpdatePolling(refreshPolicy: () => void, lastChecked: RefObject<number | null>,
  state: RefObject<UpdateState>, verdict: ForceUpdatePolicy | null) {
  const beacon = useRef<{ version: string; next: number; delay: number } | null>(null);
  const poll = useRef<(newVersion?: string) => void>(() => {});
  useEffect(() => {
    // 策略和定时检查不依赖事件通道，订阅失败期间仍由快照同步结果。
    let checking = false;
    let failures = 0;
    let nextAttempt = 0;
    const check = async (version?: string) => {
      if (checking || ["checking", "installing", "ready", "downloading", "verifying"].includes(state.current.phase)) return;
      if (version) {
        // 策略可能先于镜像到达。按目标版本退避，不让每次切换窗口都打到清单。
        const prev = beacon.current;
        if (prev?.version === version && Date.now() < prev.next) return;
        const delay = prev?.version === version ? Math.min(prev.delay * 2, HOUR) : POLICY_INTERVAL;
        beacon.current = { version, next: Date.now() + delay, delay };
      } else if (Date.now() < nextAttempt) return;
      checking = true;
      try {
        await api.checkUpdate();
        failures = 0;
        nextAttempt = Date.now() + HOUR / 2;
      } catch {
        nextAttempt = Date.now() + Math.min(HOUR, 60_000 * 2 ** Math.min(failures++, 6));
      } finally { checking = false; }
    };
    poll.current = check;
    let lastPolicy = Date.now();
    const policy = () => { lastPolicy = Date.now(); refreshPolicy(); };
    policy();
    const startup = window.setTimeout(() => void check(), 3000);
    const interval = window.setInterval(() => void check(), HOUR);
    const sentinel = window.setInterval(policy, POLICY_INTERVAL);
    const resume = () => {
      if (document.hidden) return;
      if (!lastChecked.current || Date.now() - lastChecked.current > HOUR / 2) void check();
      if (Date.now() - lastPolicy >= 60_000) policy();
    };
    window.addEventListener("focus", resume);
    document.addEventListener("visibilitychange", resume);
    return () => {
      window.clearTimeout(startup);
      window.clearInterval(interval);
      window.clearInterval(sentinel);
      window.removeEventListener("focus", resume);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [refreshPolicy, lastChecked, state]);

  useEffect(() => {
    if (!verdict) return;
    const latest = verdict.latestVersion;
    if (latest && verdict.currentVersion && compareVersion(latest, verdict.currentVersion) > 0 &&
        compareVersion(latest, state.current.info?.version ?? "0.0.0") > 0) poll.current(latest);
    const alarms = [verdict.graceUntil, verdict.expiresAt].map(date => Date.parse(date ?? "") - Date.now())
      .filter(ms => ms > 0 && ms < 2 ** 31 - 1).map(ms => window.setTimeout(refreshPolicy, ms));
    return () => alarms.forEach(id => window.clearTimeout(id));
  }, [verdict, state, refreshPolicy]);
}
