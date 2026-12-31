//! TimerBox 库入口：装配 Tauri 应用、系统托盘、插件与命令。
//!
//! 从旧名 stepbot 升级过来时要处理两件事（详见 `migrate`）：数据目录搬家、
//! 清掉旧自启注册表项。两者都在 setup 的最前面完成，早于读配置。

pub mod agent;
pub mod app_state;
pub mod atomic;
pub mod checkin;
pub mod cloud;
pub mod commands;
pub mod config;
#[path = "../../cloud/src/后台签到.rs"]
mod daily;
pub mod daily_store;
pub mod diag;
mod install_activity;
#[path = "../../cloud/src/install_event.rs"]
mod install_event;
pub mod logger;
pub mod mac_window;
pub mod marker;
pub mod migrate;
/// MiniMax Code 设备授权、续期与签名。与云端共用同一份实现。
#[path = "../../cloud/src/minimax_login.rs"]
pub mod minimax_login;
/// 魔搭 ModelScope 签到协议（Cookie 认证 + 账单回读）。与云端共用同一份实现。
#[path = "../../cloud/src/modelscope.rs"]
pub mod modelscope;
pub mod net;
/// New API 系站点的账号密码登录（换长期令牌 / 保存密码两条路）。
/// 与云端共用同一份实现，避免两端对同一协议的判断出现漂移。
#[path = "../../cloud/src/newapi_login.rs"]
pub mod newapi_login;
pub mod notify;
#[path = "../../cloud/src/执行读数.rs"]
pub mod readings;
pub mod run_log;
pub mod runner;
pub mod scheduler;
pub mod store;
pub mod supervisor;
pub mod token_cache;
#[path = "托盘更新.rs"]
mod tray_update;
mod ui_health;
pub mod update;
pub mod vault;
pub mod window;
pub mod window_guard;
/// WorkBuddy 官方登录与续期。与云端共用同一份实现，避免两端协议漂移。
#[path = "../../cloud/src/workbuddy_login.rs"]
pub mod workbuddy_login;
/// 星驰（sub2api）双令牌续期。同样与云端共用。
#[path = "../../cloud/src/xingchi_login.rs"]
pub mod xingchi_login;
pub mod zepp;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

use app_state::AppState;

/// 展示名，统一从这里取，避免窗口/托盘/通知各写一遍导致不一致。
pub const APP_NAME: &str = "TimerBox";

/// 系统环境变量 `WEBVIEW2_USER_DATA_FOLDER` 被第三方软件（实测 GameViewer）设置后，
/// WebView2 会无视应用自己传入的数据目录，强行让所有 WebView2 应用共用同一个文件夹。
/// 共享的目录里已有别的浏览器进程在用时，TimerBox 会卡在创建主窗口的 WebView2
/// 初始化上：进程还在、窗口不出现，而日志初始化晚于窗口创建，所以连日志都没有；
/// 之后重复启动又被这个卡住的进程用单实例锁拦住，表现成「双击打不开」。
/// 在进程内清掉它，让 Tauri 用 `app_local_data_dir`（`%LOCALAPPDATA%\com.timerbox.app`）。
#[cfg(target_os = "windows")]
fn clear_hijacked_webview_env() -> bool {
    let had = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some();
    if had {
        // SAFETY: 只在 `run()` 最开头调用，此时进程还没有启动任何线程或窗口，
        // 不存在并发读取环境变量。
        unsafe { std::env::remove_var("WEBVIEW2_USER_DATA_FOLDER") };
    }
    had
}

#[cfg(target_os = "windows")]
static WEBVIEW2_ENV_CLEARED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

// macOS 关窗只隐藏。主窗口还在时的系统退出请求包括 ⌘Q。
fn prevent_exit(quitting: bool, mac: bool, code: Option<i32>, window_alive: bool) -> bool {
    !(quitting || mac && (code.is_some() || window_alive))
}

/// 生成 Tauri 上下文，并在 mac 上把主窗口改写成 Overlay 标题栏。
///
/// **必须在 `Builder::build()` 之前**：窗口就是按这份 config 创建的。两个入口
/// （正常运行 / 更新通道诊断）共用，避免诊断模式建出一个带系统标题栏的窗口。
///
/// mac 为什么不用无边框：tao 对无边框窗口的最大化走 setFrame 硬铺而不是 zoom，
/// 会丢掉原生全屏与窗口动画，并让 `is_maximized()` 失效。详见 `mac_window`。
fn app_context() -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!();
    // 生产配置不允许非 https 更新端点（见 `tauri.conf.json` 与
    // `configured_endpoints_must_be_https`）。只有 `--verify-update-channel`
    // 诊断入口需要拿回环 http 假服务器验证整条链路（CI 冒烟用它），
    // 所以只在那个进程里临时打开插件的放行开关；正常启动的发布版永远不认。
    if diag::verifying_channel()
        && let Some(updater) = context
            .config_mut()
            .plugins
            .0
            .get_mut("updater")
            .and_then(|v| v.as_object_mut())
    {
        updater.insert(
            "dangerousInsecureTransportProtocol".into(),
            serde_json::Value::Bool(true),
        );
    }
    #[cfg(target_os = "macos")]
    mac_window::configure(&mut context);
    context
}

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
        .build(app_context())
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
    // 必须在任何 WebView2 窗口创建之前清掉：窗口创建早于 setup 与日志初始化。
    #[cfg(target_os = "windows")]
    WEBVIEW2_ENV_CLEARED.store(
        clear_hijacked_webview_env(),
        std::sync::atomic::Ordering::Relaxed,
    );

    // 诊断入口必须在建窗口之前处理：它要在没有 GUI 的情况下跑完整更新链路并退出。
    // 放在 `Builder` 之后也行，但那会多闪一个窗口、也多一次单实例检查的副作用。
    if diag::verifying_channel() {
        run_verify_channel();
        return;
    }

    let app = tauri::Builder::default()
        // 单实例必须最先注册：第二次启动时直接唤起已有窗口并退出新进程。
        // 互斥锁的键是 identifier，所以改 identifier 后新旧版本能同时运行 ——
        // 这正是必须清掉旧自启项的原因。
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 第二个进程被拦截后会走到这里，把已有窗口拉回前台。
            // 必须走 window::ensure：关窗销毁之后窗口已不存在，只 show() 的话
            // 这里会什么都不做，表现为「双击图标没反应」。
            window::ensure(app);
            log::info!("拦截重复启动，已唤起主窗口");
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
            #[cfg(target_os = "windows")]
            if WEBVIEW2_ENV_CLEARED.load(std::sync::atomic::Ordering::Relaxed) {
                log::warn!(
                    "已忽略系统环境变量 WEBVIEW2_USER_DATA_FOLDER：它会劫持 WebView2 数据目录，导致启动卡在创建窗口"
                );
            }

            ui_health::init(app);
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

            let (cfg, load_notes) = config::load_reported(&data_dir);
            for note in &load_notes {
                // 读不出来或损坏是用户必须知道的事；找回留档也记一笔备查
                log::warn!("读配置：{}", note.describe());
            }
            let want_autostart = cfg.autostart;
            // 窗口几何要先取出来：cfg 马上会被 move 进 AppState，而 apply 几何
            // 必须发生在 manage 之后（setup 内 manage 完 try_state 还取不到）
            let window_prefs = cfg.window.clone();
            let state = AppState::new(data_dir.clone(), cfg);
            state.note_config_load(load_notes);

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

            // mac 菜单栏图标必须是单色 template：彩色图标在菜单栏里是一块糊状色块，
            // 深色外观下尤其看不清。template 只用 alpha 通道，系统按菜单栏深浅自动反色。
            // `icon_templated` 在 Windows 上等同 `icon`，所以不需要分平台调用。
            // 注意别用已废弃的 `icon_as_template`：mac CI 的 clippy 是 -D warnings。
            let icon = {
                #[cfg(target_os = "macos")]
                {
                    tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))
                        .expect("托盘模板图标损坏")
                }
                #[cfg(not(target_os = "macos"))]
                {
                    app.default_window_icon().expect("缺少默认窗口图标").clone()
                }
            };
            let _tray = TrayIconBuilder::with_id("main-tray")
                .icon_templated(icon)
                .menu(&menu)
                .title(APP_NAME)
                .tooltip("TimerBox · 本地定时任务")
                .show_menu_on_left_click(cfg!(target_os = "macos"))
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => window::ensure(app),
                    "run" => {
                        // 菜单回调在 Tauri 主事件循环线程同步执行，直接跑会把窗口冻住
                        // 几十秒（账号间隔 + 网络重试）。必须挪到独立线程。
                        let app = app.clone();
                        std::thread::spawn(move || commands::trigger_all(&app, "托盘"));
                    }
                    "quit" => {
                        // 必须先标记「用户主动退出」，否则 ExitRequested 里会把
                        // 这次退出也拦下来，表现为菜单点「退出」没反应
                        if let Some(state) = app.try_state::<AppState>() {
                            state
                                .quitting
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if cfg!(target_os = "macos") {
                        return;
                    }
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        // 同样走 ensure：窗口可能已被销毁，这里必须能重建
                        window::ensure(tray.app_handle());
                    }
                })
                .build(app)?;

            app.manage(state);
            // AI 管家的会话与计划只在内存里；和 AppState 一样要在起线程之前就位
            app.manage(agent::AgentState::default());
            tray_update::start(handle.clone());

            // 恢复上次的窗口尺寸/位置，首次启动按工作区居中。
            // 放在 setup 里而不是等前端，是为了避免「先按默认尺寸画一帧再跳」。
            if let Some(w) = app.get_webview_window(window::MAIN) {
                window::apply_saved_geometry(&w, &window_prefs);
                // conf 里 visible=false（防启动白闪），首次启动必须在这里显式显示
                window::reveal(&w);
            }

            // 签到登记的整理必须在调度线程之前：上一次运行若在提交前退出，
            // 留下的 Prepared 登记要先清掉，否则补跑会被当成重复触发。
            commands::recover_checkins(&handle);
            // 后台自动核对：把「结果待核实 / 签到待确认」在当天内自动查清楚，
            // 查到已签到就自动落成已签到，不再等用户去点。
            commands::start_auto_recheck(&handle);

            // 先 manage 再起线程：调度线程第一件事就是 trigger_task，而它要
            // 通过 State<AppState> 拿配置；顺序反了会读到「状态未就绪」空转一轮。
            install_activity::start(&handle, data_dir.clone());
            app.state::<AppState>().start_scheduler(&handle);
            // 云端同步线程：未配对时什么都不做，配对后每 30 秒心跳一次。
            // 放在调度器之后起：它可能立刻触发手动执行，要保证状态已就绪。
            cloud::sync::start(handle.clone());
            commands::refresh_tray_title(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    // 几何必须在销毁前记下：窗口没了就读不到 inner_size / outer_position
                    window::save_prefs(window);

                    // mac 惯例：关窗只隐藏，应用继续留在 Dock / 菜单栏。
                    // 全屏时必须走状态机（先退出全屏、再隐藏）：直接 hide 会把窗口
                    // 留在已经进入的全屏 Space 上，用户看到的是一个空的桌面空间。
                    #[cfg(target_os = "macos")]
                    {
                        api.prevent_close();
                        mac_window::hide();
                        log::info!("关窗：macOS 隐藏到托盘（保留窗口状态）");
                    }

                    // Windows：前端有未提交输入时不销毁，本次退化成隐藏（保留
                    // WebView 里的内容）；干净时才真正销毁，释放约 90MB。
                    // 判断放后端而不是让前端 preventDefault，是因为「是否销毁」是
                    // 窗口生命周期决策，由一处统一掌握比前后端各拦一半更难出错。
                    #[cfg(not(target_os = "macos"))]
                    {
                        let dirty = window
                            .app_handle()
                            .try_state::<AppState>()
                            .map(|s| s.dirty.load(std::sync::atomic::Ordering::SeqCst))
                            .unwrap_or(false);

                        if dirty {
                            api.prevent_close();
                            let _ = window.hide();
                            log::info!("关窗：检测到未提交输入，改为隐藏到托盘（保留窗口状态）");
                        } else {
                            // 不调 prevent_close：窗口连同 WebView2 进程组一起销毁。
                            // 调度线程只用 AppState 与 trigger_task，不依赖窗口存在。
                            log::info!("关窗：销毁窗口以释放 WebView2 内存");
                        }
                    }
                }
                // mac 专属：系统换屏 / Dock 显隐 / 台前调度都会改工作区，窗口可能
                // 被摆到工作区外，右上角的自绘按钮跟着跑出屏幕。详见 `window_guard`。
                //
                // `cfg` 只包住匹配臂、不包住整个 match：Windows 上这些分支不参与
                // 编译，也不会让 `event` 变成「没被匹配过」的未使用值。
                #[cfg(target_os = "macos")]
                WindowEvent::Resized(_) if window.label() == window::MAIN => {
                    window_guard::guard(window, window_guard::Trigger::Resize);
                }
                #[cfg(target_os = "macos")]
                WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. }
                    if window.label() == window::MAIN =>
                {
                    window_guard::guard(window, window_guard::Trigger::Resize);
                }
                #[cfg(target_os = "macos")]
                WindowEvent::Focused(true) if window.label() == window::MAIN => {
                    // 必须当场修：切应用回来可能只来这一个事件，等不到第二次。
                    window_guard::guard(window, window_guard::Trigger::Focus);
                }
                WindowEvent::Destroyed if window.label() == window::MAIN => {
                    ui_health::closed(window.app_handle());
                    // 观察者绑定在 NSWindow 上，窗口销毁后必须摘掉，否则重建时
                    // 会留下指向旧窗口的引用。
                    #[cfg(target_os = "macos")]
                    mac_window::detach();
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            ui_health::ui_heartbeat,
            install_activity::panel_action,
            ui_health::export_diagnostics,
            commands::get_config,
            commands::save_config,
            commands::preview_run_now,
            commands::run_now,
            commands::run_task,
            commands::get_status,
            commands::get_logs,
            commands::clear_logs,
            commands::log_cloud_system_event,
            commands::add_account,
            commands::remove_account,
            commands::set_password,
            commands::set_account_enabled,
            commands::add_task,
            commands::add_zepp_tasks,
            commands::zepp_list_devices,
            commands::zepp_min_gap_block,
            commands::preview_checkin,
            commands::add_manual_checkin,
            commands::confirm_manual_checkin,
            commands::open_workbuddy,
            commands::bind_daily,
            commands::bind_daily_login,
            commands::bind_xingchi_login,
            commands::start_workbuddy_login,
            commands::poll_workbuddy_login,
            commands::commit_workbuddy_login,
            commands::workbuddy_login_state,
            commands::refresh_daily_balance,
            commands::start_xingchi_login,
            commands::poll_xingchi_login,
            commands::commit_xingchi_login,
            commands::cancel_xingchi_login,
            commands::start_minimax_login,
            commands::poll_minimax_login,
            commands::commit_minimax_login,
            commands::cancel_minimax_login,
            commands::open_minimax_url,
            commands::remove_task,
            commands::list_checkin_templates,
            commands::probe_site,
            commands::add_checkin_site,
            commands::remove_checkin_site,
            commands::add_checkin_task,
            commands::start_site_bind,
            commands::cancel_site_bind,
            commands::unbind_site_account,
            commands::acknowledge_checkin,
            commands::recheck_checkin,
            commands::get_cloud_state,
            commands::cloud_login,
            commands::cloud_register_code,
            commands::cloud_register,
            commands::cloud_password_reset_code,
            commands::cloud_password_reset,
            commands::cloud_connect_device,
            commands::cloud_logout,
            commands::get_app_cloud_dashboard,
            commands::ack_app_cloud_issues,
            commands::get_cloud_admin_overview,
            commands::create_cloud_invite,
            commands::set_cloud_tenant_status,
            commands::set_cloud_registration,
            commands::set_cloud_site_limit,
            commands::rotate_cloud_keys,
            commands::set_cloud_user_password,
            commands::change_cloud_admin_password,
            commands::trigger_cloud_task,
            commands::trigger_remote_cloud_task,
            // 会员中心与会员运营（云端中心 / 管理端）
            commands::get_membership_plans,
            commands::get_membership_status,
            commands::create_membership_order,
            commands::list_membership_orders,
            commands::get_membership_order,
            commands::cancel_membership_order,
            commands::scan_membership_order_claims,
            commands::claim_membership_order_payment,
            commands::claim_membership_order_duplicate,
            commands::refresh_membership_topup,
            commands::preview_redeem_code,
            commands::redeem_membership_code,
            commands::check_cloud_quota,
            commands::get_membership_downgrade,
            commands::set_membership_keep,
            commands::list_billing_appeals,
            commands::submit_billing_appeal,
            commands::check_refund_eligibility,
            commands::admin_list_billing_appeals,
            commands::admin_approve_billing_appeal,
            commands::admin_reject_billing_appeal,
            commands::list_membership_notices,
            commands::mark_membership_notice_read,
            commands::mark_all_membership_notices_read,
            commands::get_membership_history,
            commands::get_referral_summary,
            commands::create_referral_code,
            commands::appeal_referral,
            commands::list_my_compensations,
            commands::admin_create_membership_codes,
            commands::admin_list_membership_codes,
            commands::admin_disable_membership_code,
            commands::admin_create_code_batch,
            commands::admin_list_code_batches,
            commands::admin_code_batch_detail,
            commands::admin_disable_code_batch,
            commands::admin_list_shadow_diffs,
            commands::admin_grant_membership_batch,
            commands::admin_run_launch_gift,
            commands::admin_trial_policy,
            commands::admin_set_membership_enabled,
            commands::admin_set_membership_suspend,
            commands::admin_list_daily_close,
            commands::admin_set_usage_timezone,
            commands::admin_list_billing_orders,
            commands::admin_list_unmatched,
            commands::admin_link_unmatched,
            commands::admin_ignore_unmatched,
            commands::admin_reopen_unmatched,
            commands::admin_list_referrals,
            commands::admin_set_referral_rule,
            commands::admin_revoke_referral,
            commands::admin_flag_referral,
            commands::admin_list_incidents,
            commands::admin_create_incident,
            commands::admin_update_incident,
            commands::admin_incident_candidates,
            commands::admin_create_incident_batch,
            commands::admin_incident_batch,
            commands::admin_run_incident_batch,
            commands::admin_retry_incident_batch,
            commands::admin_export_incident_batch,
            commands::admin_compensate_user,
            commands::admin_record_refund,
            commands::admin_order_payments,
            commands::admin_close_partial_order,
            commands::admin_settle_partial_order,
            commands::admin_revoke_claim_order,
            commands::admin_list_refunds,
            commands::admin_complete_refund,
            commands::admin_list_billing_tasks,
            commands::admin_done_billing_task,
            commands::admin_billing_metrics,
            commands::set_cloud_origin,
            commands::test_cloud,
            commands::pair_device,
            commands::unpair_device,
            commands::sync_now,
            commands::retry_cloud_credentials,
            commands::set_task_cloud,
            commands::get_autostart,
            commands::set_autostart,
            commands::log_frontend_error,
            commands::open_log_file,
            commands::get_log_path,
            commands::set_window_dirty,
            // AI 管家（盒仔玥玥）：设置与密钥、连接测试、会话与计划确认
            commands::agent_get_settings,
            commands::agent_update_settings,
            commands::agent_set_api_key,
            commands::agent_clear_api_key,
            commands::agent_test_connection,
            commands::agent_send,
            commands::agent_preview,
            commands::agent_confirm,
            commands::agent_cancel,
            commands::agent_audit_list,
            commands::agent_stop,
            update::check_update,
            update::download_update,
            update::install_update,
            update::restart_update,
            tray_update::update_preferences,
            update::cancel_download,
            update::get_update_state,
            update::update_activity,
            update::update_policy_verdict,
            update::quit_app,
            // 跨平台注册：mac 上走原生全屏状态机，其它平台是空实现。
            mac_window::mac_main_window_action,
            mac_window::mac_main_window_mode,
        ])
        .build(app_context())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        // mac：点 Dock 图标得把窗口叫回来。
        //
        // tao 的 `applicationShouldHandleReopen` 直接返回 `has_visible_windows`
        // （tao-0.38.0/src/platform_impl/macos/app_delegate.rs:154）。窗口只是被
        // `hide()` 时它是 false，AppKit 就什么都不做 —— 而我们在 mac 上的关窗
        // 语义正是「隐藏」，于是点 Dock 图标毫无反应，用户只能从菜单栏托盘进。
        // 走 `window::ensure`：它同时处理「窗口已销毁要先重建」和「最小化要还原」。
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = &event {
            crate::window::ensure(app_handle);
        }

        // 关窗销毁最后一个窗口后，Tauri 会触发 ExitRequested 并默认退出进程。
        // 对一个托盘常驻应用来说这是灾难：关个窗口就把所有定时任务停掉，而用户
        // 完全不会意识到（没有报错、没有提示）。保留显式退出和升级重启。
        //
        // 这一条是实测抓出来的：改造后第一次关窗，宿主进程直接消失，
        // 只剩 WebView2 少了一个 —— 如果不拦，功能会从「省内存」变成「关窗即停」。
        if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
            let quitting = app_handle
                .try_state::<AppState>()
                .map(|state| state.quitting.load(std::sync::atomic::Ordering::SeqCst))
                .unwrap_or(false);
            let alive =
                cfg!(target_os = "macos") && app_handle.get_webview_window(window::MAIN).is_some();
            if prevent_exit(quitting, cfg!(target_os = "macos"), code, alive) {
                api.prevent_exit();
            }
        }
    });
}

#[test]
fn closing_last_window_keeps_scheduler_but_explicit_quit_and_restart_work() {
    assert!(prevent_exit(false, false, None, false));
    assert!(prevent_exit(false, true, None, false));
    assert!(!prevent_exit(false, true, None, true));
    assert!(!prevent_exit(false, true, Some(0), false));
    assert!(!prevent_exit(true, false, Some(0), true));
}

/// 扫源码里的真实命令属性行（不是注释里的示例）。属性与 `fn` 之间可能夹
/// `#[allow(...)]` 等其它属性，所以向下看几行找函数名。
#[cfg(test)]
fn tauri_command_names(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let mark = line.trim();
        if mark != "#[tauri::command]" && !mark.starts_with("#[tauri::command(") {
            continue;
        }
        for next in lines.iter().skip(i + 1).take(8) {
            let t = next.trim();
            if t.starts_with("//") {
                continue;
            }
            if let Some(pos) = t.find("fn ") {
                let name: String = t[pos + 3..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    out.push(name);
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// 守卫接线而不是行为：每个 `#[tauri::command]` 都必须出现在 `generate_handler!` 里。
///
/// 漏注册时编译、clippy、其它单测全绿，只有用户真去点时前端才收到「命令不存在」。
/// 抽名函数与下界断言一起守住「扫描逻辑失效后空转通过」。
#[test]
fn all_tauri_commands_are_registered_in_invoke_handler() {
    let lib = include_str!("lib.rs");
    let block = lib
        .split(".invoke_handler(tauri::generate_handler![")
        .nth(1)
        .expect("必须保留 invoke_handler(generate_handler![...])")
        .split("])")
        .next()
        .unwrap();
    let registered: Vec<&str> = block.lines().map(str::trim).collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs(&root, &mut files);
    let mut checked = 0;
    let mut missing = Vec::new();
    for file in files {
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if name == "tests.rs" || name.ends_with("_tests.rs") || name.contains("测试") {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&file) else {
            continue;
        };
        for cmd in tauri_command_names(&src) {
            checked += 1;
            let suffix = format!("::{cmd},");
            if !registered
                .iter()
                .any(|line| line.ends_with(&suffix) || *line == format!("{cmd},"))
            {
                missing.push(format!("{}::{cmd}", file.display()));
            }
        }
    }
    assert!(
        checked >= 80,
        "对账样本只有 {checked} 条，扫描逻辑可能已失效，别让它空转通过"
    );
    assert!(
        missing.is_empty(),
        "声明了但没进 generate_handler!，前端一调就报「命令不存在」：{missing:#?}"
    );
}

#[test]
fn tauri_command_scanner_reads_attributes_and_ignores_docs_and_plain_fns() {
    let src = "#[tauri::command]\n#[allow(clippy::too_many_arguments)]\npub async fn foo_bar(a: i32) {}\n\npub fn plain() {}\n/// #[tauri::command]\nfn documented() {}\n";
    assert_eq!(tauri_command_names(src), vec!["foo_bar"]);
}

/// 系统级 `WEBVIEW2_USER_DATA_FOLDER` 会让窗口创建卡死，而窗口创建早于 setup 与日志
/// 初始化：清理必须位于 `run()` 最前面、`Builder` 之前，否则出了事连日志都留不下。
#[test]
fn startup_clears_hijacked_webview_env_before_building_app() {
    let src = include_str!("lib.rs");
    let run_fn = src.find("pub fn run() {").expect("找不到 run 入口");
    let rest = &src[run_fn..];
    let clear = rest
        .find("clear_hijacked_webview_env()")
        .expect("run() 必须调用 clear_hijacked_webview_env()");
    let builder = rest
        .find("let app = tauri::Builder::default()")
        .expect("找不到 Builder 构建");
    assert!(clear < builder, "必须在创建应用与窗口之前清理环境变量");
}
