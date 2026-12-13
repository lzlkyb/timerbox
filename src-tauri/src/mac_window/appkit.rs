//! macOS 原生窗口接入：Overlay 标题栏、隐藏交通灯、全屏过渡跟踪。
//!
//! **为什么 mac 上不用 `decorations: false`。** tao 对无边框窗口的最大化走的是
//! `setFrame(visibleFrame)` 硬铺，而不是 AppKit 的 `zoom:`（tao 0.38
//! `src/platform_impl/macos/util/async.rs:82-95`：styleMask 不含 `Titled` 就走
//! 硬设）。结果是 `is_maximized()` 失效、原生全屏与窗口动画也一起丢。所以 mac
//! 上把配置改回 `decorations: true` + `TitleBarStyle::Overlay` + 隐藏标题，
//! 再把系统交通灯藏掉、改用自绘按钮 —— 窗口保留原生行为，观感仍是自绘的。
//!
//! 本文件只在 macOS 编译（`mac_window.rs` 的 `mod` 有 `cfg`），Windows 上不参与
//! 构建，所以推 mac CI 之前只能靠类型审查。

use super::{Action, Effect, Mode, WindowFlow};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    MainThreadMarker,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSWindow, NSWindowButton, NSWindowDidEnterFullScreenNotification,
    NSWindowDidExitFullScreenNotification, NSWindowStyleMask,
    NSWindowWillEnterFullScreenNotification, NSWindowWillExitFullScreenNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSNotificationName};
use std::{
    cell::RefCell,
    ptr::NonNull,
    sync::atomic::{AtomicU8, AtomicU64, Ordering},
    time::Duration,
};
use tauri::{Emitter, EventTarget, WebviewWindow, Wry};

const MODE_EVENT: &str = "app:mac-window-mode";
type Observer = Retained<ProtocolObject<dyn NSObjectProtocol>>;

struct Controller {
    id: u64,
    epoch: u64,
    native: Retained<NSWindow>,
    window: WebviewWindow,
    flow: WindowFlow,
    observers: Vec<Observer>,
}

thread_local! {
    static MAIN: RefCell<Option<Controller>> = const { RefCell::new(None) };
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static MODE: AtomicU8 = AtomicU8::new(Mode::Windowed as u8);

impl Drop for Controller {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        for observer in &self.observers {
            let token: &ProtocolObject<dyn NSObjectProtocol> = observer;
            // SAFETY: These tokens all came from this notification center.
            unsafe { center.removeObserver(token.as_ref()) };
        }
    }
}

/// 把 `tauri.conf.json` 里给 Windows 准备的无边框配置，在 mac 上换成 Overlay。
///
/// 必须在 `Builder::build()` 之前调用：它按这份 config 创建主窗口。`window.rs`
/// 的重建路径也按平台分支，两处口径要一致，否则销毁后重建出来的窗口会退化。
pub fn configure(context: &mut tauri::Context<Wry>) {
    if let Some(main) = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|window| window.label == crate::window::MAIN)
    {
        main.decorations = true;
        main.title_bar_style = tauri::TitleBarStyle::Overlay;
        main.hidden_title = true;
    }
}

pub fn is_windowed() -> bool {
    MODE.load(Ordering::Acquire) == Mode::Windowed as u8
}

fn native_window(window: &WebviewWindow) -> Option<Retained<NSWindow>> {
    // SAFETY: Tauri returns this live window's NSWindow. The caller is on the AppKit thread.
    unsafe { Retained::retain(window.ns_window().ok()?.cast::<NSWindow>()) }
}

fn hide_system_buttons(window: &NSWindow) {
    for kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = window.standardWindowButton(kind) {
            button.setHidden(true);
        }
    }
}

fn stable_mode(window: &NSWindow) -> Mode {
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        Mode::Fullscreen
    } else {
        Mode::Windowed
    }
}

fn observe(
    window: &NSWindow,
    name: &NSNotificationName,
    action: impl Fn() + Send + 'static,
) -> Observer {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| action());
    // SAFETY: The observer is scoped to this window. AppKit posts its window notifications on
    // the main thread, and the block captures only Send data.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(name),
            Some(window),
            None,
            &block,
        )
    }
}

fn install(window: &WebviewWindow, native: &Retained<NSWindow>) {
    let already_installed = MAIN.with_borrow(|slot| {
        slot.as_ref().is_some_and(|controller| {
            Retained::as_ptr(&controller.native) == Retained::as_ptr(native)
        })
    });
    if already_installed {
        cancel_pending();
        return;
    }

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mode = stable_mode(native);
    // SAFETY: These are the public AppKit notification constants.
    let observers = unsafe {
        vec![
            observe(native, NSWindowWillEnterFullScreenNotification, move || {
                started(id, Mode::Entering)
            }),
            observe(native, NSWindowDidEnterFullScreenNotification, move || {
                finished(id, Mode::Fullscreen)
            }),
            observe(native, NSWindowWillExitFullScreenNotification, move || {
                started(id, Mode::Exiting)
            }),
            observe(native, NSWindowDidExitFullScreenNotification, move || {
                finished(id, Mode::Windowed)
            }),
        ]
    };
    MAIN.with(|slot| {
        drop(slot.replace(Some(Controller {
            id,
            epoch: 0,
            native: native.clone(),
            window: window.clone(),
            flow: WindowFlow {
                mode,
                ..Default::default()
            },
            observers,
        })));
    });
    publish_mode(window, mode);
}

/// 首次显示与重建后显示都走这里：装观察者、藏交通灯、再 show。
///
/// 交通灯必须在 show **之后**再藏一次：AppKit 会在窗口重新上屏时按 styleMask
/// 把标准按钮重新摆出来，只在 show 前藏会看到一帧三个按钮。
pub fn show(window: &WebviewWindow) {
    let window = window.clone();
    DispatchQueue::main().exec_async(move || {
        // 拿不到 marker 说明这个回调没跑在主线程上，此时碰 AppKit 是未定义行为。
        // 绑定到 `_main` 而不是丢掉返回值：`MainThreadMarker` 本身没有 must_use，
        // 写成裸语句时 clippy 看不见这个断言。
        let _main = MainThreadMarker::new().expect("show() 必须在主线程执行");
        if let Some(native) = native_window(&window) {
            install(&window, &native);
            hide_system_buttons(&native);
        }
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    });
}

pub fn detach() {
    MAIN.with(|slot| drop(slot.take()));
    MODE.store(Mode::Windowed as u8, Ordering::Release);
}

pub fn cancel_pending() {
    MAIN.with_borrow_mut(|slot| {
        if let Some(controller) = slot {
            controller.flow.cancel_deferred();
        }
    });
}

fn publish_mode(window: &WebviewWindow, mode: Mode) {
    MODE.store(mode as u8, Ordering::Release);
    let _ = window.emit_to(EventTarget::window(window.label()), MODE_EVENT, mode.name());
}

fn update(id: u64, change: impl FnOnce(&mut WindowFlow) -> Option<Effect>) {
    let current = MAIN.with_borrow_mut(|slot| {
        let controller = slot.as_mut().filter(|controller| controller.id == id)?;
        let previous = controller.flow.mode;
        let effect = change(&mut controller.flow);
        let mode = controller.flow.mode;
        let changed = (previous != mode).then(|| {
            controller.epoch += 1;
            (mode, controller.epoch)
        });
        Some((controller.window.clone(), changed, effect))
    });
    let Some((window, changed, effect)) = current else {
        return;
    };
    if let Some((mode, epoch)) = changed {
        publish_mode(&window, mode);
        if mode.transitioning() {
            watch_transition(id, epoch);
        }
    }
    if let Some(effect) = effect {
        execute(id, &window, effect);
    }
}

fn execute(id: u64, window: &WebviewWindow, effect: Effect) {
    let result = match effect {
        Effect::SetFullscreen(enter) => window.set_fullscreen(enter),
        Effect::Hide => window.hide(),
        Effect::Minimize => window.minimize(),
        Effect::ToggleMaximize => window.is_maximized().and_then(|maximized| {
            if maximized {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }),
    };
    if let Err(error) = result {
        log::warn!("macOS 主窗口 #{id} {effect:?} 执行失败: {error}");
    }
}

fn started(id: u64, mode: Mode) {
    update(id, |flow| {
        flow.observe_start(mode);
        None
    });
}

fn finished(id: u64, mode: Mode) {
    // 立刻记下完成通知。看门狗不能跑到一个「delegate 正在本轮 run loop 里恢复
    // styleMask」的完成态前面去。
    MAIN.with_borrow_mut(|slot| {
        if let Some(controller) = slot.as_mut().filter(|controller| controller.id == id) {
            controller.flow.observe_completion(mode);
        }
    });
    // 让 tao 的 NSWindow delegate 先把 styleMask 与 normal frame 恢复好，
    // 再藏交通灯、放行排队的 hide/minimize。
    DispatchQueue::main().exec_async(move || {
        let native = MAIN.with_borrow(|slot| {
            slot.as_ref()
                .filter(|controller| controller.id == id && controller.flow.completed.is_some())
                .map(|controller| controller.native.clone())
        });
        if let Some(native) = native {
            hide_system_buttons(&native);
        }
        update(id, WindowFlow::finish_observed);
    });
}

fn watch_transition(id: u64, epoch: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        DispatchQueue::main().exec_async(move || {
            let current = MAIN.with_borrow(|slot| {
                slot.as_ref()
                    .filter(|controller| {
                        controller.id == id
                            && controller.epoch == epoch
                            && controller.flow.completed.is_none()
                    })
                    .map(|controller| (controller.native.clone(), controller.window.clone()))
            });
            if let Some((native, window)) = current {
                // tao 在 did-exit delegate 里清 fullscreen；styleMask 可能已经变了，
                // 但窗口还在退出原生全屏 Space。两个都读，取更保守的那个。
                let mode = if window.is_fullscreen().unwrap_or(true) {
                    Mode::Fullscreen
                } else {
                    stable_mode(&native)
                };
                update(id, |flow| {
                    flow.wait_expired(mode);
                    None
                });
                let _ = window.emit("app:mac-window-transition-delayed", ());
                log::warn!("macOS 主窗口全屏过渡在 6 秒内没有完成");
            }
        });
    });
}

fn dispatch_action(action: Action) {
    DispatchQueue::main().exec_async(move || {
        let id = MAIN.with_borrow(|slot| slot.as_ref().map(|controller| controller.id));
        if let Some(id) = id {
            update(id, |flow| flow.request(action));
        }
    });
}

/// 走状态机的关闭：全屏时先退出全屏，再隐藏。
///
/// `lib.rs` 的 `CloseRequested` 在 macOS 上必须调它，不能直接 `window.hide()`。
pub fn hide() {
    dispatch_action(Action::Hide);
}

/// IPC 入口的实现体。命令包装在 `mac_window.rs`，那边是全平台注册的。
pub fn apply_action(window: WebviewWindow, action: Action) {
    if window.label() == crate::window::MAIN {
        dispatch_action(action);
    }
}

pub fn mode_name() -> &'static str {
    match MODE.load(Ordering::Acquire) {
        x if x == Mode::Entering as u8 => Mode::Entering,
        x if x == Mode::Fullscreen as u8 => Mode::Fullscreen,
        x if x == Mode::Exiting as u8 => Mode::Exiting,
        _ => Mode::Windowed,
    }
    .name()
}
