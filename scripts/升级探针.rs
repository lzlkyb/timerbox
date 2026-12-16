//! 两个源码目录共用编译时指定的证据目录，重启后不依赖工作目录或进程环境。
use crate::{app_state::AppState, config, run_log, runner, update};
use chrono::{Datelike, Local};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::Duration};
use tauri::Manager;

#[cfg(target_os = "macos")]
#[path = "Mac验收.rs"]
mod mac;

fn root() -> &'static Path {
    Path::new(env!("P3_RECORD_DIR"))
}

static LEGACY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn seed(dir: &Path) {
    let historical = env!("P3_BEFORE") == "0.2.4";
    let legacy_file = || fs::read_to_string(config::data_file(dir))
        .is_ok_and(|s| !s.is_empty() && !s.starts_with("v2:"));
    if env!("CARGO_PKG_VERSION") != env!("P3_BEFORE") {
        // 在新版加载和自动保存之前取证。新版不得补建测试配置。
        LEGACY.set(legacy_file()).unwrap();
        return;
    }
    assert!(!config::data_file(dir).exists());
    let mut cfg = config::AppConfig::default();
    cfg.autostart = false;
    cfg.accounts.push(
        serde_json::from_value(serde_json::json!({
            "id": "acc-p3",
            "user": "p3@example.invalid",
            "password": "",
            "enabled": true,
        }))
        .unwrap(),
    );
    // 跨午夜时限制到目标星期，防止启动补跑误触发昨天的同一时刻。
    let due = Local::now() + chrono::Duration::minutes(3);
    let task = &mut cfg.tasks[0];
    task.id = "p3-clock".into();
    task.name = "P3 本地模拟任务".into();
    if historical {
        task.name = "旧版保留任务 024".into();
        if let config::TaskSpec::ZeppStep {
            min_step,
            max_step,
            verify,
            ..
        } = &mut task.spec
        {
            *min_step = 12340;
            *max_step = 12349;
            *verify = false;
        }
    }
    // 新版一条刷步任务只跑绑定的启用账号；v0.2.4 没有这个字段，反序列化时忽略。
    let mut spec = serde_json::to_value(&task.spec).unwrap();
    if let Some(obj) = spec.as_object_mut() {
        obj.insert("account_id".into(), serde_json::json!("acc-p3"));
    }
    task.spec = serde_json::from_value(spec).unwrap();
    task.schedule.times = vec![due.format("%H:%M").to_string()];
    task.schedule.weekdays = vec![due.weekday().num_days_from_sunday()];
    task.schedule.jitter_mins = 0;
    config::sanitize(&mut cfg).unwrap();
    config::save(dir, &cfg).unwrap();
    LEGACY.set(legacy_file()).unwrap();
}

pub fn simulate(account: &config::Account) -> runner::AccountResult {
    assert_eq!(account.user, "p3@example.invalid");
    runner::AccountResult {
        user: "p3".into(),
        success: true,
        step: Some(12345),
        cloud_step: None,
        reading: None,
        device: "local".into(),
        message: "p3-ok".into(),
        elapsed_ms: 0,
        from_cache: false,
    }
}

#[tauri::command]
pub async fn p3_record(app: tauri::AppHandle, phase: String) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    if phase == "after" && mac::relaunch(&app).await? {
        return Ok(true);
    }
    if !matches!(
        phase.as_str(),
        "start" | "before" | "after" | "done" | "failed"
    ) {
        return Err("phase".into());
    }
    let state = app.state::<AppState>();
    let tasks = state.config.lock().unwrap().tasks.clone();
    let log = run_log::load(&state.data_dir);
    let status = update::get_update_state();
    let historical_task = tasks.first().is_some_and(|task| {
        task.id == "p3-clock" && task.name == "旧版保留任务 024" && task.enabled && !task.cloud
            && task.schedule.jitter_mins == 0 && task.schedule.times.len() == 1
            && task.schedule.weekdays.len() == 1
            && matches!(task.spec, config::TaskSpec::ZeppStep { min_step: 12340, max_step: 12349, verify: false, .. })
    });
    let policy_verified = phase == "before" && fs::read(state.data_dir.join("update-policy-cache.json"))
        .ok().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|cache| serde_json::from_str::<serde_json::Value>(cache["body"].as_str()?).ok())
        .is_some_and(|p| p["latestVersion"] == "0.2.5" && p["enforced"] == false);
    let exe = fs::read_to_string(root().join("exe.txt")).unwrap();
    let installed = std::env::current_exe().unwrap().canonicalize().unwrap()
        == Path::new(&exe).canonicalize().unwrap();
    // v2→v3 升级会给刷步任务补上 account_id（预期变化）；摘要只看任务本身，
    // 不把迁移补出的字段算进去，否则升级后「配置没变」的断言必红。
    let mut tasks_json = serde_json::to_value(&tasks).unwrap();
    if let Some(list) = tasks_json.as_array_mut() {
        for task in list {
            if let Some(obj) = task.as_object_mut() {
                obj.remove("account_id");
            }
        }
    }
    let digest: String = Sha256::digest(serde_json::to_vec(&tasks_json).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let info = serde_json::json!({
        "pid": std::process::id(), "version": app.package_info().version.to_string(),
        "installed": installed, "at": Local::now().timestamp(),
        "platform": format!("{}-{}", if cfg!(windows) { "windows" } else { "darwin" }, std::env::consts::ARCH),
        "tasks": tasks.len(), "digest": digest,
        "legacy": LEGACY.get(), "historicalTask": historical_task, "policyVerified": policy_verified,
        "next": state.sched.next_run_ts_of("p3-clock"), "runs": log.len(),
        "scheduled": log.first().is_some_and(|r| r.task_id == "p3-clock" && r.trigger == "定时"
            && r.success == 1 && r.failed == 0 && r.results.len() == 1
            && r.results[0].success && r.results[0].message == "p3-ok"),
        "state": status.phase, "target": status.info.map(|i| i.version),
    });
    let record = || {
        crate::atomic::write(
            &root().join(format!("{phase}.json")),
            info.to_string().as_bytes(),
        )
        .map_err(|_| "record".to_string())
    };
    if phase != "done" {
        record()?;
    }
    #[cfg(target_os = "macos")]
    if phase == "after" {
        mac::windows(&app).await?;
        crate::commands::set_autostart(app.clone(), app.state(), true)?;
    }
    if matches!(phase.as_str(), "before" | "done" | "failed") {
        let image = root().join(format!("{phase}.png"));
        let dest = image.clone();
        app.get_webview_window("main")
            .ok_or("window")?
            .with_webview(move |view| capture(view, &dest))
            .map_err(|_| "capture")?;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if fs::read(&image).is_ok_and(|b| b.ends_with(b"IEND\xaeB\x60\x82")) {
                if phase == "done" {
                    record()?;
                }
                return Ok(false);
            }
        }
        return Err("screenshot".into());
    }
    Ok(false)
}

// 只截应用自己的 WebView，避免采集桌面、通知和路径，也无需屏幕录制授权。
#[cfg(windows)]
fn capture(view: tauri::webview::PlatformWebview, dest: &Path) {
    use webview2_com::{CapturePreviewCompletedHandler, Microsoft::Web::WebView2::Win32::*};
    use windows::{
        Win32::{System::Com::*, UI::Shell::SHCreateStreamOnFileEx},
        core::HSTRING,
    };
    unsafe {
        let stream = SHCreateStreamOnFileEx(
            &HSTRING::from(dest),
            (STGM_CREATE | STGM_WRITE | STGM_SHARE_EXCLUSIVE).0,
            0,
            true,
            None,
        )
        .unwrap();
        let handler = CapturePreviewCompletedHandler::create(Box::new(|result| result));
        view.controller()
            .CoreWebView2()
            .unwrap()
            .CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &handler,
            )
            .unwrap();
    }
}

#[cfg(target_os = "macos")]
fn capture(view: tauri::webview::PlatformWebview, dest: &Path) {
    unsafe extern "C" {
        fn p3_snapshot(view: *mut std::ffi::c_void, path: *const std::ffi::c_char);
    }
    let path = std::ffi::CString::new(dest.as_os_str().as_encoded_bytes()).unwrap();
    unsafe { p3_snapshot(view.inner(), path.as_ptr()) };
}
