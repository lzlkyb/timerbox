import { useCallback, useEffect, useState } from "react";

/** 用户的选择：跟随系统 / 固定浅色 / 固定深色 */
export type ThemeMode = "system" | "light" | "dark";

export const THEME_MODES: ThemeMode[] = ["system", "light", "dark"];

export const MODE_LABEL: Record<ThemeMode, string> = {
  system: "自动",
  light: "浅色",
  dark: "深色",
};

export const MODE_HINT: Record<ThemeMode, string> = {
  system: "跟随 Windows 的浅色/深色设置",
  light: "始终使用浅色界面",
  dark: "始终使用深色界面",
};

/** 存储键名。首帧引导脚本 public/theme-boot.js 里也写着同一个键，改这里必须同步改那边。 */
export const STORAGE_KEY = "timerbox.theme";

export function readMode(): ThemeMode {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    return v === "light" || v === "dark" ? v : "system";
  } catch {
    return "system";
  }
}

/**
 * 系统是否深色。
 *
 * 取不到 `matchMedia` 时按深色处理：本软件原本就是深色界面，
 * 让「自动」在老环境里保持原样，比突然变白更安全。jsdom 就属于这种情况。
 */
export function systemPrefersDark(): boolean {
  try {
    if (typeof window.matchMedia !== "function") return true;
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  } catch {
    return true;
  }
}

export function resolveTheme(mode: ThemeMode): "light" | "dark" {
  if (mode === "light" || mode === "dark") return mode;
  return systemPrefersDark() ? "dark" : "light";
}

/** 写到 html 元素上：CSS 只看 `data-theme`，`data-theme-mode` 留给调试与引导脚本对齐。 */
export function applyTheme(mode: ThemeMode) {
  const root = document.documentElement;
  root.dataset.theme = resolveTheme(mode);
  root.dataset.themeMode = mode;
}

export function useTheme() {
  const [mode, setModeState] = useState<ThemeMode>(readMode);

  const [systemDark, setSystemDark] = useState(systemPrefersDark);
  useEffect(() => {
    applyTheme(mode);
    // 「自动」要跟着系统设置实时切换（比如日落时 Windows 自动转深色）
    if (mode !== "system" || typeof window.matchMedia !== "function") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    setSystemDark(mq.matches);
    const onChange = () => { setSystemDark(mq.matches); applyTheme("system"); };
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [mode]);

  const setMode = useCallback((next: ThemeMode) => {
    try {
      localStorage.setItem(STORAGE_KEY, next);
    } catch {
      /* 隐私模式/配额满时退化成「本次会话有效」，不影响使用 */
    }
    setModeState(next);
  }, []);

  return { mode, setMode, dark: mode === "system" ? systemDark : mode === "dark" };
}
