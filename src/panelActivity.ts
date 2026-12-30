import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const changed = "timerbox:panel-activity";
let nativeVisible = true;

function setVisible(shown: boolean) {
  if (shown === nativeVisible) return;
  nativeVisible = shown;
  document.documentElement.toggleAttribute("data-panel-paused", !shown);
  document.dispatchEvent(new Event(changed));
}

// 只暂停界面刷新。调度、同步和软件更新均有自己的生命周期。
export function whileVisible(callback: () => void, interval: number, immediate = false) {
  let timer: number | undefined;
  const sync = (refresh = true) => {
    if (document.hidden || !nativeVisible) {
      window.clearInterval(timer);
      timer = undefined;
    } else if (timer === undefined) {
      timer = window.setInterval(callback, interval);
      if (refresh) callback();
    }
  };
  const handle = () => sync();
  document.addEventListener("visibilitychange", handle);
  document.addEventListener(changed, handle);
  sync(immediate);
  return () => {
    window.clearInterval(timer);
    document.removeEventListener("visibilitychange", handle);
    document.removeEventListener(changed, handle);
  };
}

// 与 WebView 同寿命。休眠恢复后立即回应，避免后台计时器被系统延迟导致误判。
export function monitorPanel() {
  let lastDay = -1;
  const action = (event: Event) => {
    if (!event.isTrusted || document.hidden || !nativeVisible) return;
    const day = Math.floor((Date.now() + 8 * 3600000) / 86400000);
    if (day === lastDay) return;
    lastDay = day;
    void invoke("panel_action").catch(() => { if (lastDay === day) lastDay = -1; });
  };
  window.addEventListener("pointerdown", action, true);
  window.addEventListener("keydown", action, true);
  let revision = 0;
  const beat = () => {
    if (!document.getElementById("root")?.childElementCount) return;
    const sent = ++revision;
    void invoke<boolean>("ui_heartbeat").then(visible => {
      if (sent === revision) setVisible(visible);
    }).catch(() => {});
  };
  void listen<boolean>("app:panel-visible", ({ payload }) => {
    revision++;
    setVisible(payload);
    if (payload) beat();
  }).catch(() => {});
  void listen("app:panel-probe", beat).catch(() => {});
  window.addEventListener("focus", beat);
  window.setInterval(beat, 15_000);
  window.requestAnimationFrame(beat);
}
