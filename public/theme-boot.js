/* 首帧主题引导。
 *
 * 必须在 CSS 之前同步执行：等 React 挂载再设 data-theme，会先按默认主题画一帧
 * 再跳成目标主题，肉眼能看到的闪。放 public/ 而不是内联，是因为 tauri.conf.json
 * 的 CSP 是 `script-src 'self'`，内联脚本会被直接拦掉（页面全白且无报错提示）。
 * 键名与 src/theme.ts 的 STORAGE_KEY 必须一致。
 */
(function () {
  var root = document.documentElement;
  var mode = "system";
  try {
    var saved = localStorage.getItem("timerbox.theme");
    if (saved === "light" || saved === "dark") mode = saved;
  } catch (e) {
    /* localStorage 不可用时按系统设置走 */
  }

  var dark;
  if (mode === "light" || mode === "dark") {
    dark = mode === "dark";
  } else if (typeof window.matchMedia === "function") {
    dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  } else {
    dark = true; /* 老环境保持原来的深色界面 */
  }

  root.setAttribute("data-theme", dark ? "dark" : "light");
  root.setAttribute("data-theme-mode", mode);
})();
