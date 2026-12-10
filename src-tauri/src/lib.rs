//! stepbot 库入口：装配 Tauri 应用、系统托盘、插件与命令。

pub mod app_state;
pub mod atomic;
pub mod commands;
pub mod config;
pub mod marker;
pub mod notify;
pub mod run_log;
pub mod runner;
pub mod scheduler;
pub mod store;
pub mod token_cache;
pub mod zepp;

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

use app_state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // 单实例必须最先注册：第二次启动时直接唤起已有窗口并退出新进程
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 第二个进程被拦截后会走到这里，把已有窗口拉回前台
            match app.get_webview_window("main") {
                Some(w) => {
                    let unmin = w.unminimize().is_ok();
                    let shown = w.show().is_ok();
                    let focused = w.set_focus().is_ok();
                    eprintln!(
                        "[single-instance] 拦截重复启动，唤起主窗口 unminimize={unmin} show={shown} focus={focused}"
                    );
                }
                None => eprintln!("[single-instance] 拦截重复启动，但未找到主窗口"),
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            let handle = app.handle().clone();
            // 必须用 local 数据目录：`app_data_dir()` 在 Windows 指向 Roaming，
            // 而实际配置在 %LOCALAPPDATA%\<identifier> —— 用错会让软件读到空配置，
            // 表现为账号列表为空、定时按默认时间跑、刷步一次都不执行。
            let data_dir = app
                .path()
                .app_local_data_dir()
                .expect("无法解析应用数据目录");
            let cfg = config::load(&data_dir);
            let want_autostart = cfg.autostart;
            let state = AppState::new(data_dir.clone(), cfg);
            let sched = Arc::clone(&state.sched);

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
                    eprintln!("[autostart] 应用配置失败 enabled={want_autostart}: {e}");
                }
            }

            // 托盘菜单
            let show = MenuItem::with_id(app, "show", "打开主窗口", true, None::<&str>)?;
            let run = MenuItem::with_id(app, "run", "立即刷一次", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "退出 stepbot", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &run, &sep, &quit])?;

            let icon = app.default_window_icon().expect("缺少默认窗口图标").clone();
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon(icon)
                .menu(&menu)
                .title("stepbot")
                .tooltip("stepbot · 本地刷步数")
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
                        std::thread::spawn(move || commands::trigger_run(&app, "托盘"));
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

            // 启动定时调度线程（带数据目录：补跑需要读写 marker）
            scheduler::spawn(handle.clone(), sched, data_dir);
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
            commands::get_status,
            commands::get_logs,
            commands::clear_logs,
            commands::add_account,
            commands::remove_account,
            commands::set_password,
            commands::set_account_enabled,
            commands::get_autostart,
            commands::set_autostart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
