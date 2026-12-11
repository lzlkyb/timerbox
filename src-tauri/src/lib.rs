//! TimerBox 库入口：装配 Tauri 应用、系统托盘、插件与命令。
//!
//! 从旧名 stepbot 升级过来时要处理两件事（详见 `migrate`）：数据目录搬家、
//! 清掉旧自启注册表项。两者都在 setup 的最前面完成，早于读配置。

pub mod app_state;
pub mod atomic;
pub mod commands;
pub mod config;
pub mod logger;
pub mod marker;
pub mod migrate;
pub mod notify;
pub mod run_log;
pub mod runner;
pub mod scheduler;
pub mod store;
pub mod supervisor;
pub mod token_cache;
pub mod update;
pub mod zepp;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

use app_state::AppState;

/// 展示名，统一从这里取，避免窗口/托盘/通知各写一遍导致不一致。
pub const APP_NAME: &str = "TimerBox";

/// 跑一次更新通道诊断并退出。
///
/// 需要一个最小的 Tauri 应用上下文（`Update` 依赖插件的配置与当前 exe 路径），
/// 但不建窗口 —— 这个模式只用来在命令行里验证链路。
fn run_verify_channel() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let data_dir = app
                .path()
                .app_local_data_dir()
                .expect("无法解析应用数据目录");
            logger::init(&data_dir);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("构建诊断上下文失败");

    // manage 必须在 build 之后：`setup` 闭包里拿到的是 `&mut App`，
    // 那时把 AppState 塞进去在部分平台上取不回来（实测 setup 内 manage 后
    // `app.state()` 仍 panic "state() called before manage()"）。
    // build 之后 handle 已稳定，在这里 manage 更可靠。
    let data_dir = app
        .path()
        .app_local_data_dir()
        .expect("无法解析应用数据目录");
    let cfg = config::load(&data_dir);
    app.manage(app_state::AppState::new(data_dir, cfg));

    let code = update::verify_channel::run(app.handle());
    std::process::exit(code);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 诊断入口必须在建窗口之前处理：它要在没有 GUI 的情况下跑完整更新链路并退出。
    // 放在 `Builder` 之后也行，但那会多闪一个窗口、也多一次单实例检查的副作用。
    if std::env::args().any(|a| a == "--verify-update-channel") {
        run_verify_channel();
        return;
    }

    tauri::Builder::default()
        // 单实例必须最先注册：第二次启动时直接唤起已有窗口并退出新进程。
        // 互斥锁的键是 identifier，所以改 identifier 后新旧版本能同时运行 ——
        // 这正是必须清掉旧自启项的原因。
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 第二个进程被拦截后会走到这里，把已有窗口拉回前台
            match app.get_webview_window("main") {
                Some(w) => {
                    let unmin = w.unminimize().is_ok();
                    let shown = w.show().is_ok();
                    let focused = w.set_focus().is_ok();
                    log::info!(
                        "拦截重复启动，唤起主窗口 unminimize={unmin} show={shown} focus={focused}"
                    );
                }
                None => log::warn!("拦截重复启动，但未找到主窗口"),
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            let handle = app.handle().clone();
            // 必须用 local 数据目录：`app_data_dir()` 在 Windows 指向 Roaming，
            // 而实际配置在 %LOCALAPPDATA%\<identifier> —— 用错会让软件读到空配置，
            // 表现为账号列表为空、定时按默认时间跑、一次都不执行。
            let data_dir = app
                .path()
                .app_local_data_dir()
                .expect("无法解析应用数据目录");

            // 日志必须最先初始化：后面每一步（迁移、读配置、自启）都可能要留下证据，
            // 而 release 构建没有控制台，晚一步初始化就等于这几步全部无声。
            logger::init(&data_dir);

            // 改名迁移：必须在 config::load 之前，否则读到的是空配置
            let report = migrate::migrate_data_dir(&data_dir);
            if report.did_migrate() {
                log::info!(
                    "已从 {} 迁移: {}",
                    report
                        .from
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    report.copied.join(", ")
                );
            }
            // 旧 productName 的自启项留着会让旧版和新版开机同时启动、各写一份数据
            migrate::remove_legacy_autostart();

            let cfg = config::load(&data_dir);
            let want_autostart = cfg.autostart;
            let state = AppState::new(data_dir.clone(), cfg);

            // 开机自启按配置落地：注册表项可能指向上次的 exe（debug 换 release），
            // 所以每次启动都重写一遍，而不是只在开关变化时写。
            {
                use tauri_plugin_autostart::ManagerExt;
                let auto = app.autolaunch();
                let r = if want_autostart {
                    auto.enable()
                } else {
                    auto.disable()
                };
                if let Err(e) = r {
                    log::error!("开机自启应用配置失败 enabled={want_autostart}: {e}");
                }
            }

            // 托盘菜单
            let show = MenuItem::with_id(app, "show", "打开主窗口", true, None::<&str>)?;
            let run = MenuItem::with_id(app, "run", "立即执行全部任务", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "退出 TimerBox", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &run, &sep, &quit])?;

            let icon = app.default_window_icon().expect("缺少默认窗口图标").clone();
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(icon)
                .menu(&menu)
                .title(APP_NAME)
                .tooltip("TimerBox · 本地定时任务")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "run" => {
                        // 菜单回调在 Tauri 主事件循环线程同步执行，直接跑会把窗口冻住
                        // 几十秒（账号间隔 + 网络重试）。必须挪到独立线程。
                        let app = app.clone();
                        std::thread::spawn(move || commands::trigger_all(&app, "托盘"));
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                })
                .build(app)?;

            app.manage(state);

            // 先 manage 再起线程：调度线程第一件事就是 trigger_task，而它要
            // 通过 State<AppState> 拿配置；顺序反了会读到「状态未就绪」空转一轮。
            app.state::<AppState>().start_scheduler(&handle);
            commands::refresh_tray_title(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            // 关闭窗口时隐藏到托盘，不退出程序（托盘菜单可真正退出）
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::run_now,
            commands::run_task,
            commands::get_status,
            commands::get_logs,
            commands::clear_logs,
            commands::add_account,
            commands::remove_account,
            commands::set_password,
            commands::set_account_enabled,
            commands::add_task,
            commands::remove_task,
            commands::get_autostart,
            commands::set_autostart,
            commands::log_frontend_error,
            commands::open_log_file,
            commands::get_log_path,
            update::check_update,
            update::download_update,
            update::install_update,
            update::cancel_download,
            update::get_update_state,
            update::update_policy_verdict,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
