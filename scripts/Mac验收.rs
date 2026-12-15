//! 只注入托管 Mac 上的临时应用。等待原生状态，不依赖隐藏后会被节流的 JS。
use super::root;
use crate::{
    app_state::AppState,
    commands,
    mac_window::{self, Action},
    run_log, window,
};
use std::{fs, time::Duration};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use tokio::time::{sleep, timeout};

async fn check(name: &str, seconds: u64, ready: impl Fn() -> bool) -> Result<(), String> {
    timeout(Duration::from_secs(seconds), async {
        while !ready() {
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .map_err(|_| name.to_string())?;
    fs::write(
        root().join(format!("{name}.ok")),
        std::process::id().to_string(),
    )
    .map_err(|_| name.to_string())
}

fn shown(w: &WebviewWindow) -> bool {
    mac_window::mode_name() == "windowed"
        && matches!(w.is_fullscreen(), Ok(false))
        && matches!(w.is_visible(), Ok(true))
        && matches!(w.is_minimized(), Ok(false))
}

pub async fn windows(app: &AppHandle) -> Result<(), String> {
    let w = app.get_webview_window(window::MAIN).ok_or("window")?;
    check("visible", 10, || shown(&w)).await?;
    let monitor = w.current_monitor().ok().flatten().ok_or("monitor")?;
    let area = monitor.work_area();
    let (x, y) = (area.position.x, area.position.y);
    let (width, height) = (area.size.width, area.size.height);
    w.set_position(PhysicalPosition::new(x + width as i32 + 500, y))
        .map_err(|_| "move")?;
    w.set_size(PhysicalSize::new(width + 400, height + 400))
        .map_err(|_| "size")?;
    // 至少跨过一轮几何防抖，不能在 set_size 尚未落地时把旧的正常窗口当成修复成功。
    sleep(Duration::from_millis(1000)).await;
    check("geometry", 10, || {
        let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) else {
            return false;
        };
        shown(&w)
            && pos.x.abs_diff(x) <= 2
            && pos.y.abs_diff(y) <= 2
            && size.width.abs_diff(width) <= 2
            && size.height.abs_diff(height) <= 2
    })
    .await?;

    let enter = || mac_window::apply_action(w.clone(), Action::ToggleFullscreen);
    let full = || mac_window::mode_name() == "fullscreen" && matches!(w.is_fullscreen(), Ok(true));
    enter();
    check("fullscreen", 15, full).await?;
    mac_window::apply_action(w.clone(), Action::Minimize);
    check("minimized", 15, || {
        mac_window::mode_name() == "windowed" && matches!(w.is_minimized(), Ok(true))
    })
    .await?;
    window::ensure(app);
    check("restored", 10, || shown(&w)).await?;
    enter();
    check("fullscreen-again", 15, full).await?;
    w.close().map_err(|_| "close")?;
    let hidden = || {
        mac_window::mode_name() == "windowed"
            && matches!(w.is_visible(), Ok(false))
            && matches!(w.is_fullscreen(), Ok(false))
            && matches!(w.is_minimized(), Ok(false))
    };
    check("hidden", 15, hidden).await?;
    let state = app.state::<AppState>();
    if !run_log::load(&state.data_dir).is_empty() {
        return Err("already ran".into());
    }
    check("background", 200, || {
        hidden() && run_log::load(&state.data_dir).len() == 1
    })
    .await?;
    window::ensure(app);
    check("reopened", 10, || shown(&w)).await
}

fn relaunch_note(case: &str, value: &str) -> String {
    let _ = fs::write(root().join(format!("relaunch-{case}.txt")), value);
    value.to_string()
}

pub async fn relaunch(app: &AppHandle) -> Result<bool, String> {
    let Ok(case) = std::env::var("TIMERBOX_P3_CASE") else {
        return Ok(false);
    };
    let expected = match case.as_str() {
        "moved" => true,
        "disable" => {
            commands::set_autostart(app.clone(), app.state(), false)?;
            false
        }
        "disabled" => false,
        _ => return Err("case".into()),
    };
    let w = app.get_webview_window(window::MAIN).ok_or("window")?;
    if app.state::<AppState>().config.lock().unwrap().autostart != expected
        || commands::get_autostart(app.clone())? != expected
    {
        return Err(relaunch_note(&case, "autostart"));
    }
    if let Err(err) = check(&case, 10, || shown(&w)).await {
        return Err(relaunch_note(&case, &err));
    }
    relaunch_note(&case, "menu-sent");
    unsafe extern "C" {
        fn p3_command_q() -> i32;
    }
    let name = case.clone();
    app.run_on_main_thread(move || unsafe {
        if p3_command_q() == 0 {
            let _ = fs::write(root().join(format!("relaunch-{name}.txt")), "menu-not-handled");
        }
    })
    .map_err(|_| relaunch_note(&case, "menu-dispatch"))?;
    Ok(true)
}
