//! 窗口生命周期：创建、复用、几何记忆、圆角与关闭行为。
//!
//! ## 为什么要「销毁」而不是「隐藏」
//!
//! 旧实现关窗只 `hide()`，WebView2 进程组会一直活着。实测基线（同类 Tauri 2 +
//! React 单窗口的 cc-bridge）：6 个 WebView2 进程合计约 90MB。TimerBox 是常驻托盘
//! 的形态，窗口一天里绝大部分时间都是关着的，这 90MB 纯属白占。
//!
//! 改成销毁后必须回答一个问题：**销毁窗口会不会让定时任务停掉？** 不会。调度线程
//! 只用 `State<AppState>` 与 `trigger_task`，而它内部所有 `emit` 都是 `let _ =`
//! （投递失败被丢弃）。这是本模块存在的前提，改动调度器时不要破坏它。
//!
//! ## 未保存输入的取舍
//!
//! 销毁会丢掉 DOM 状态。新增账号表单里填了一半的邮箱/密码、密码框里改了还没失焦
//! 的值，都只在内存里。所以前端可以上报一个 dirty 标记：dirty 时本次关窗退化成
//! `hide()`（保留状态），干净时才真正销毁。宁可偶尔多留一个 webview，也不能静默
//! 吞掉用户刚敲进去的东西。

use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::app_state::AppState;
use crate::config::{MAX_WIN_H, MAX_WIN_W, MIN_WIN_H, MIN_WIN_W, WindowPrefs};

/// 主窗口 label。托盘、菜单、单实例回调都靠它定位窗口，只在这里写一次。
pub const MAIN: &str = "main";

mod placement;

/// 显示或重建主窗口。
///
/// 所有「用户想把窗口叫出来」的入口（托盘左键、托盘菜单、第二次启动）都必须走
/// 这里，而不是各自 `get_webview_window().show()` —— 窗口被销毁后那句 `if let
/// Some` 会静默什么都不做，表现为「点托盘没反应」，而且不报错。
pub fn ensure(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        crate::ui_health::on_reopen(&window);
        // mac 走同一套显示流程，顺带把可能被 AppKit 重新摆出来的交通灯藏回去。
        #[cfg(target_os = "macos")]
        crate::mac_window::show(&window);
        #[cfg(not(target_os = "macos"))]
        {
            // 最小化状态下只 show() 不会还原，任务栏里仍是缩略图
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        return;
    }

    match build(app) {
        Ok(window) => {
            let _ = window.set_focus();
            log::info!("主窗口已重建（此前已被销毁）");
        }
        Err(error) => log::error!("重建主窗口失败: {error}"),
    }
}

/// 按上次记住的几何信息创建主窗口。
///
/// 先 `visible(false)` 建、设好尺寸与位置、再 `show()`：否则用户会看到窗口在
/// 默认位置闪一下再跳到记忆位置。
fn build(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let prefs = read_prefs(app);

    let defaults = WindowPrefs::default();
    let mut builder = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title(crate::APP_NAME)
        .inner_size(defaults.width as f64, defaults.height as f64)
        .min_inner_size(MIN_WIN_W as f64, MIN_WIN_H as f64)
        .resizable(true)
        .visible(false);

    // 与 `tauri.conf.json` 保持一致（mac 上那份配置在启动前被
    // `mac_window::configure` 改写过，见该函数）。这里漏一段，销毁后重建出来的
    // 窗口就会退回系统标题栏 / 退回 mac 的无边框，界面上突然多出一条没画的灰条。
    //
    // mac 故意**不用**无边框：tao 对无边框窗口的最大化走 setFrame 硬铺而不是
    // zoom，会丢掉原生全屏、窗口动画，并让 is_maximized() 失效。
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .decorations(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
    }
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.decorations(false);
    }

    let window = builder.build()?;

    apply_geometry(&window, &prefs);
    apply_round_corners(&window);
    reveal(&window);
    Ok(window)
}

/// 首次显示窗口：先把底色刷成当前主题，再 `show()`。
///
/// 无边框之后，WebView 首帧到达之前露出来的就是窗口背景色。留着系统默认白底，
/// 深色主题用户每次启动都会先白一下（以前有系统标题栏挡着，不明显）。
///
/// `theme()` 读的是**系统**主题；用户在界面里手动选的「深色」存在 WebView 的
/// localStorage 里，这一层读不到。选了「深色」而系统是浅色的用户，启动时仍会
/// 浅闪一下。要彻底对齐得让前端在首帧后回报主题，属于另一件事，先不做。
/// **conf 里 `visible` 是 false（防启动白闪），首次启动也走这里 show。**
/// 漏了这一步就是「启动后桌面上什么都没有」，而且不报错。
pub fn reveal(window: &WebviewWindow) {
    apply_background(window);
    // mac 的显示不能只 `show()`：Overlay 标题栏要装全屏观察者、把系统交通灯藏掉，
    // 否则用户会看到一排原生红黄绿按钮压在我们自绘的按钮上面。
    #[cfg(target_os = "macos")]
    crate::mac_window::show(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window.show();
}

/// 首帧底色，与 `src/tokens.css` 的 `--bg` 保持一致（浅色 #f4f1eb / 深色 #191817）。
///
/// 无边框/Overlay 窗口在 WebView 首帧到达之前露出来的就是窗口背景色，留着系统
/// 默认白底，深色用户每次启动都会先白一下。
fn apply_background(window: &WebviewWindow) {
    let dark = matches!(window.theme(), Ok(tauri::Theme::Dark));
    let (r, g, b) = if dark { (25, 24, 23) } else { (244, 241, 235) };
    let _ = window.set_background_color(Some(tauri::window::Color(r, g, b, 255)));
}

/// 启动时把记忆的几何应用到 `tauri.conf.json` 已经建好的主窗口上。
///
/// 显式收 `prefs` 而不是自己读 `AppState`：`setup` 里刚 `manage` 完时
/// `try_state` 还取不到（会返回 `None`），那样几何会静默失效。
///
/// 与 `build` 共用 `apply_geometry`：两条路径（首次启动走 conf、销毁后重建走
/// `build`）如果各写一份，迟早会出现「重建的窗口记不住位置」这种只在特定路径
/// 复现的差异。
pub fn apply_saved_geometry(window: &WebviewWindow, prefs: &WindowPrefs) {
    apply_geometry(window, prefs);
    apply_round_corners(window);
}

/// 在显示前按目标屏幕的缩放和可用区域计算，避免把任务栏算进窗口高度。
fn apply_geometry(window: &WebviewWindow, prefs: &WindowPrefs) {
    // 按物理坐标匹配；macOS 的 monitor_from_point 接收的是点，Retina 下会选错屏。
    let saved = prefs.x.zip(prefs.y).and_then(|(x, y)| {
        window.available_monitors().ok()?.into_iter().find(|m| {
            let pos = m.position();
            let size = m.size();
            (pos.x..pos.x.saturating_add(size.width as i32)).contains(&x)
                && (pos.y..pos.y.saturating_add(size.height as i32)).contains(&y)
        })
    });
    let restore_position = saved.is_some();
    let monitor = saved
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let mut available = area.size;
        // work_area 限制外框，set_size 接收内容区。
        if let (Ok(outer), Ok(inner)) = (window.outer_size(), window.inner_size()) {
            available.width = available
                .width
                .saturating_sub(outer.width.saturating_sub(inner.width));
            available.height = available
                .height
                .saturating_sub(outer.height.saturating_sub(inner.height));
        }
        if available.width > 0 && available.height > 0 {
            let (position, size) = placement::resolve(
                prefs,
                monitor.scale_factor(),
                area.position,
                available,
                restore_position,
            );
            // 先切换显示器，避免跨屏 DPI 变化再次缩放刚设置的物理尺寸。
            let _ = window.set_position(position);
            // 极高缩放下工作区可能小于常规下限，仅此时放宽当前窗口的限制。
            let logical = size.to_logical::<f64>(monitor.scale_factor());
            if logical.width < MIN_WIN_W as f64 || logical.height < MIN_WIN_H as f64 {
                let _ = window.set_min_size(Some(tauri::LogicalSize::new(
                    logical.width.min(MIN_WIN_W as f64),
                    logical.height.min(MIN_WIN_H as f64),
                )));
            }
            let _ = window.set_size(size);
        }
    } else {
        let _ = window.center();
    }
    if prefs.maximized {
        let _ = window.maximize();
    }
}

/// 读取记忆的几何信息；没有则给默认值。
fn read_prefs(app: &AppHandle) -> WindowPrefs {
    app.try_state::<AppState>()
        .map(|state| {
            state
                .config
                .lock()
                .map(|cfg| cfg.window.clone())
                .unwrap_or_else(|e| e.into_inner().window.clone())
        })
        .unwrap_or_default()
}

/// 把当前窗口几何写回配置。
///
/// 收 `&tauri::Window` 而不是 `WebviewWindow`：`on_window_event` 回调给的就是 `Window`，
/// 在那里再转一次类型只会多一个可能失败的 `get_webview_window`。
///
/// **最大化时不要记尺寸和位置**：那时 `inner_size` 是铺满屏幕的结果、`outer_position`
/// 是最大化后的坐标，记下来会让下次启动直接把窗口开成最大化尺寸，用户反而要手动
/// 拉回来。只记 `maximized` 这个事实本身。
pub fn save_prefs(window: &tauri::Window) {
    let Some(state) = window.app_handle().try_state::<AppState>() else {
        return;
    };
    let maximized = window.is_maximized().unwrap_or(false);

    let (size, pos) = if maximized {
        (None, None)
    } else {
        (window.inner_size().ok(), window.outer_position().ok())
    };

    {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.window.maximized = maximized;
        cfg.window.wide_default_applied = true;
        if let Some(s) = size {
            cfg.window.width = s.width.clamp(MIN_WIN_W, MAX_WIN_W);
            cfg.window.height = s.height.clamp(MIN_WIN_H, MAX_WIN_H);
        }
        if let Some(p) = pos {
            cfg.window.x = Some(p.x);
            cfg.window.y = Some(p.y);
        }
    }

    // 持锁做 IO 是为了避免「窗口几何」与「同时进行的保存配置」互相覆盖。
    // 关窗是低频事件，阻塞可忽略；但写成释放锁后再存，就可能把用户刚改的
    // 任务配置用一份旧快照覆盖掉。
    let snapshot = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(error) = crate::config::save(&state.data_dir, &snapshot) {
        log::warn!("保存窗口尺寸失败: {error}");
    }
}

/// Win11 的窗口圆角。
///
/// 直接调 `dwmapi` 而不是引 `windows` crate：tauri 自己也依赖 `windows`，
/// 版本对不上时会出现「两个同名类型不兼容」这种纯麻烦。一个 `DwmSetWindowAttribute`
/// 的裸声明足够，而且 Win10 上它只是返回 `E_INVALIDARG`，不会失败退出。
#[cfg(windows)]
pub fn apply_round_corners(window: &WebviewWindow) {
    /// Win11 起支持；`DWM_WINDOW_CORNER_PREFERENCE`
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    /// `DWMWCP_ROUND`
    const DWMWCP_ROUND: i32 = 2;

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attribute: u32,
            value: *const core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let preference = DWMWCP_ROUND;
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd.0 as isize,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
    };
    if hr < 0 {
        // Win10 走到这里。这不是故障，圆角是纯观感，不支持就保持方角。
        log::debug!("DWM 圆角不受支持（通常为 Win10）: hr={hr:#x}");
    }
}

#[cfg(not(windows))]
pub fn apply_round_corners(_window: &WebviewWindow) {}
