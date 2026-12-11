import { useEffect } from "react";
import { api } from "./api";

const HOUR = 60 * 60 * 1000;
const POLICY_INTERVAL = 5 * 60 * 1000;

/** 后台节奏独立于展示状态：启动、小时轮询、回前台补查；失败指数退避。 */
export function useUpdatePolling(refreshPolicy: () => void, lastChecked: { current: number | null }) {
  useEffect(() => {
    let alive = true;
    let checking = false;
    let failures = 0;
    let nextAttempt = 0;
    const check = async () => {
      if (checking || Date.now() < nextAttempt) return;
      checking = true;
      try {
        await api.checkUpdate();
        failures = 0;
        nextAttempt = Date.now() + 30 * 60 * 1000;
      } catch (e) {
        failures += 1;
        nextAttempt = Date.now() + Math.min(HOUR, 60_000 * 2 ** Math.min(failures - 1, 6));
        if (alive) void api.logFrontendError("后台检查更新失败", String(e)).catch(() => {});
      } finally {
        checking = false;
      }
    };
    refreshPolicy();
    const startup = window.setTimeout(() => { void check(); }, 3000);
    const interval = window.setInterval(() => { void check(); }, HOUR);
    const sentinel = window.setInterval(refreshPolicy, POLICY_INTERVAL);
    const onFocus = () => {
      if (!lastChecked.current || Date.now() - lastChecked.current > 30 * 60 * 1000) {
        void check();
        refreshPolicy();
      }
    };
    window.addEventListener("focus", onFocus);
    return () => {
      alive = false;
      window.clearTimeout(startup);
      window.clearInterval(interval);
      window.clearInterval(sentinel);
      window.removeEventListener("focus", onFocus);
    };
  }, [refreshPolicy, lastChecked]);
}
