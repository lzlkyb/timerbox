//! 只监测主界面，不接触调度器、任务和账号。
use crate::{AppState, window::MAIN};
use std::{
    sync::{Mutex, atomic::Ordering},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

const STALE: Duration = Duration::from_secs(75);

pub(crate) struct Health {
    last: Instant,
    visible: Option<bool>,
    warned: bool,
    probing: bool,
}

impl Health {
    fn new() -> Self {
        Self {
            last: Instant::now(),
            visible: None,
            warned: false,
            probing: false,
        }
    }
    fn beat(&mut self) {
        self.last = Instant::now();
        self.warned = false;
        self.probing = false;
    }
    fn sample(&mut self, visible: bool) -> bool {
        let changed = self.visible.replace(visible) != Some(visible);
        if visible && !changed && !self.warned && self.last.elapsed() >= STALE {
            log::warn!(target: "ui_health", "unresponsive");
            self.warned = true;
        }
        changed
    }
    fn can_reload(&self, dirty: bool) -> bool {
        self.probing && self.last.elapsed() >= STALE && !dirty
    }
}

type Monitor = Mutex<Health>;

fn visible(w: &WebviewWindow) -> bool {
    w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false)
}

pub fn init(app: &tauri::App) {
    app.manage(Mutex::new(Health::new()));
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // 原始 panic 文本可能包含输入内容，只记编译位置和线程 ID。
        if let Some(location) = info.location() {
            log::error!(target: "ui_health", "panic {:?} {}:{}", std::thread::current().id(), location.file().rsplit(['/', '\\']).next().unwrap_or("?"), location.line());
        }
        previous(info);
    }));
    let app = app.handle().clone();
    std::thread::spawn(move || {
        loop {
            // macOS 缩到 Dock 可能没有窗口事件。原生查询会同步回主线程，不能持锁。
            std::thread::sleep(Duration::from_secs(if cfg!(target_os = "macos") {
                2
            } else {
                10
            }));
            let Some(w) = app.get_webview_window(MAIN) else {
                continue;
            };
            let shown = visible(&w);
            let changed = app.state::<Monitor>().lock().unwrap().sample(shown);
            if changed {
                let _ = w.emit("app:panel-visible", shown);
            }
        }
    });
}

pub fn closed(app: &AppHandle) {
    if let Some(monitor) = app.try_state::<Monitor>() {
        *monitor.lock().unwrap() = Health::new();
    }
}

#[tauri::command]
pub fn ui_heartbeat(state: tauri::State<Monitor>) -> bool {
    let mut monitor = state.lock().unwrap();
    monitor.beat();
    monitor.visible.unwrap_or(true)
}

pub fn on_reopen(w: &WebviewWindow) {
    let Some(state) = w.try_state::<Monitor>() else {
        return;
    };
    let mut monitor = state.lock().unwrap();
    if monitor.probing || monitor.last.elapsed() < STALE {
        return;
    }
    monitor.probing = true;
    drop(monitor);
    // 唤醒健康的休眠页面，只有用户要求打开且仍无回应才尝试原地重载。
    let _ = w.emit("app:panel-probe", ());
    let w = w.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        let state = w.state::<AppState>();
        let shown = visible(&w);
        let monitor = w.state::<Monitor>();
        let mut health = monitor.lock().unwrap();
        let reload = shown
            && !state.quitting.load(Ordering::SeqCst)
            && health.can_reload(state.dirty.load(Ordering::SeqCst));
        health.probing = false;
        if reload {
            health.beat();
            drop(health);
            log::warn!(target: "ui_health", "reload");
            if w.reload().is_err() {
                log::error!(target: "ui_health", "reload_failed");
            }
        }
    });
}

// 只输出固定分类、时间和计数。日志正文、路径和用户配置都不进入报告。
fn report(log: &str) -> serde_json::Value {
    let mut errors = 0;
    let mut warnings = 0;
    let mut events = Vec::new();
    for line in log.lines() {
        let Some((time, fields)) = line.split_at_checked(23) else {
            continue;
        };
        if chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S%.3f").is_err() {
            continue;
        }
        let mut fields = fields.split_whitespace();
        match fields.next() {
            Some("ERROR") => errors += 1,
            Some("WARN") => warnings += 1,
            _ => continue,
        }
        let kind = match (fields.next(), fields.next()) {
            (
                Some("ui_health:"),
                Some(tag @ ("unresponsive" | "reload" | "reload_failed" | "panic")),
            ) => tag,
            (_, Some("前端异常:")) => "render_error",
            _ => continue,
        };
        events.push(serde_json::json!({"time": time, "event": kind}));
    }
    serde_json::json!({"version": env!("CARGO_PKG_VERSION"), "os":std::env::consts::OS,
        "arch":std::env::consts::ARCH, "errors": errors, "warnings": warnings,
        "events": &events[events.len().saturating_sub(100)..]})
}

#[tauri::command]
pub async fn export_diagnostics(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let data = &state.data_dir;
    let path = data.join("TimerBox-diagnostics.json");
    let log = std::fs::read_to_string(crate::logger::log_path(data)).map_err(|e| e.to_string())?;
    crate::atomic::write(
        &path,
        serde_json::to_string_pretty(&report(&log))
            .unwrap()
            .as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_and_dirty_windows_are_protected_and_new_beat_cancels_probe() {
        let mut h = Health::new();
        h.last -= STALE;
        assert!(h.sample(false));
        assert!(!h.sample(false));
        assert!(!h.warned);
        assert!(h.sample(true));
        assert!(!h.sample(true));
        assert!(h.warned);
        h.probing = true;
        assert!(!h.can_reload(true));
        assert!(h.can_reload(false));
        h.beat();
        assert!(!h.can_reload(false));
        assert!(!h.warned);
    }
    #[test]
    fn only_known_events_are_exported() {
        let value = report(
            "2026-01-01 10:20:30.123 ERROR ui_health: panic private\n2026-01-01 10:20:30.123 WARN  net: private\n2026-01-01 10:20:30.123 ERROR ui_health: private",
        );
        assert_eq!(value["errors"], 2);
        assert_eq!(value["warnings"], 1);
        assert_eq!(value["events"].as_array().unwrap().len(), 1);
        assert!(!value.to_string().contains("private"));
    }
}
