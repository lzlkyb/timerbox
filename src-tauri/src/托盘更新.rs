//! Windows 销毁 WebView 后没有前端定时器。只在窗口不存在时接手检查和下载。
use crate::{update, window};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Default)]
struct Preferences {
    enabled: bool,
    ignored: Option<String>,
    paused: Option<String>,
    prompted: Option<String>,
}

impl Preferences {
    fn allows(&self, version: &str, mandatory: bool) -> bool {
        self.enabled
            && self.paused.as_deref() != Some(version)
            && (mandatory || self.ignored.as_deref() != Some(version))
    }
}

static PREFS: Mutex<Option<Preferences>> = Mutex::new(None);

pub(crate) fn preload_enabled() -> bool {
    PREFS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|p| p.enabled)
}

// 同一进程重新打开主窗口时，保留本轮“稍后”和暂停记录。
#[tauri::command]
pub fn update_preferences(
    enabled: bool,
    ignored: Option<String>,
    paused: Option<String>,
    prompted: Option<String>,
    restore: bool,
) -> (Option<String>, Option<String>) {
    let mut prefs = PREFS.lock().unwrap_or_else(|e| e.into_inner());
    let prefs = prefs.get_or_insert_with(Preferences::default);
    prefs.enabled = enabled;
    if !enabled {
        // 只按当前下载的来源取消，旧窗口里的状态可能已经过期。
        update::cancel_preload();
    }
    prefs.ignored = ignored;
    if !restore {
        prefs.paused = paused;
        prefs.prompted = prompted;
    }
    (prefs.paused.clone(), prefs.prompted.clone())
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last_check = None;
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            if app.get_webview_window(window::MAIN).is_some() {
                last_check = None;
                continue;
            }
            let policy = update::update_policy_verdict(app.clone())
                .await
                .ok()
                .flatten();
            let mandatory = policy.as_ref().is_some_and(|p| p["mandatory"] == true);
            let latest = policy.as_ref().and_then(|p| p["latestVersion"].as_str());
            let state = update::get_update_state();
            let newer = latest.is_some_and(|v| {
                let known = state.info.as_ref().map(|i| i.version.as_str());
                let current = app.package_info().version.to_string();
                update::sources::version_cmp(v, known.unwrap_or(&current)).is_gt()
            });
            if !newer
                && last_check
                    .is_some_and(|t: std::time::Instant| t.elapsed() < Duration::from_secs(3600))
            {
                continue;
            }
            last_check = Some(std::time::Instant::now());
            if app.get_webview_window(window::MAIN).is_some()
                || update::check_update(app.clone(), None).await != Ok(true)
            {
                continue;
            }
            let state = update::get_update_state();
            if state.phase != "available" || app.get_webview_window(window::MAIN).is_some() {
                continue;
            }
            let Some(info) = state.info else { continue };
            let allowed = PREFS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|prefs| prefs.allows(&info.version, mandatory));
            if allowed {
                let _ = update::download_update(app.clone(), Some(info.version), Some(true)).await;
            }
        }
    });
}

#[test]
fn tray_update_respects_pause_and_ignore() {
    let mut prefs = Preferences {
        enabled: true,
        ignored: Some("2".into()),
        paused: Some("3".into()),
        ..Default::default()
    };
    assert!(!prefs.allows("2", false));
    assert!(prefs.allows("2", true));
    assert!(!prefs.allows("3", true));
    assert!(prefs.allows("4", false));
    prefs.enabled = false;
    assert!(!prefs.allows("4", true));
}
