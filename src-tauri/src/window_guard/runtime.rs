//! 窗口几何自愈的运行时部分：读现场、判定、写回。
//!
//! 判定规则全在 [`super::clamp`]，这里只负责三件事：
//! 1. `Resize` 要等窗口静下来再动手（拖边框/动画期间尺寸每帧都在变）；
//! 2. 全屏与「正在进出全屏」必须排除，否则会把全屏窗口夹回工作区；
//! 3. 写入前后用防抖挡住 `set_size` / `set_position` 自己引发的事件。
//!
//! 只在 macOS 被调用（`lib.rs` 的调用点有 `cfg`），但整个文件参与全平台编译：
//! Windows 上跑一遍能发现类型/签名错误，不用等推上 mac CI。

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
use super::{Rect, Trigger, clamp_rect};

/// 静置窗口：最后一次 `Resized` 之后多久没有新事件，才认为尺寸停下来了。
///
/// 取 400ms：macOS 的窗口动画（全屏进出、台前调度）通常在 250~300ms 内结束，
/// 留一档余量，避免动画刚结束就写尺寸导致画面回弹。
const SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

/// 每次 `Resized` 自增，静置线程用它判断「等的时候有没有又来事件」。
static SETTLE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 是否已经有一个静置线程在等。避免一次拖拽里几百个事件各起一个线程。
static SETTLE_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 静置循环：一个静置窗口里没有新事件才算停稳，否则再等一个窗口。
///
/// 抽成带注入的函数是为了能单测「一直有事件就永远不动手」这个关键行为 ——
/// 用假时钟推进代次，不真的 sleep。返回最终停稳时的代次。
fn wait_until_quiet<W: FnMut(), G: Fn() -> u64>(mut wait: W, epoch: G) -> u64 {
    loop {
        let seen = epoch();
        wait();
        if epoch() == seen {
            return seen;
        }
    }
}

/// 复核并修正主窗口几何（**只由 macOS 调用**）。
///
/// 由 `lib.rs` 的 `on_window_event` 在 `Resized` 与 `Focused(true)` 上调用，
/// 两者传不同的 [`Trigger`]（行为差异见 [`super::clamp`] 模块头注释）。只处理
/// `main` 窗口（调用方判断），只读 tauri 的 `current_monitor().work_area()` ——
/// 它在 macOS 上就是 `NSScreen.visibleFrame`，不需要写 objc。
///
/// 尺寸一律走**物理像素**：`outer_size()` / `work_area()` 都是物理量，中间插一层
/// 逻辑像素换算（除 scale 再乘回去）只会在奇怪 scale（1.5 / 1.75）下丢 1~2px，
/// 让「刚好夹到工作区」的结果又溢出去。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn guard(window: &tauri::Window, trigger: Trigger) {
    if !trigger.needs_settle() {
        guard_now(window, trigger);
        return;
    }

    SETTLE_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    // 已经有线程在等了：它每轮都会重新读 GEN，所以它会把这次事件也算进去。
    if SETTLE_PENDING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }

    let win = window.clone();
    std::thread::spawn(move || {
        wait_until_quiet(
            || std::thread::sleep(SETTLE),
            || SETTLE_GEN.load(std::sync::atomic::Ordering::SeqCst),
        );
        // 先放掉「有人在等」再去修：修的过程中若又来事件，会另起一个线程跟进，
        // 而 guard_now 本来就是读当前现场再判断，重复一次不会写出错误结果。
        SETTLE_PENDING.store(false, std::sync::atomic::Ordering::SeqCst);
        guard_now(&win, Trigger::Resize);
    });
}

/// [`guard`] 的同步主体：读现场、判定、写入。`Focus` 直接走这里。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn guard_now(window: &tauri::Window, trigger: Trigger) {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use tauri::{PhysicalPosition, PhysicalSize};

    // 全屏必须最先排除，且**不能**靠尺寸去推断。
    //
    // 全屏时窗口 frame 覆盖整个屏幕（含菜单栏与 Dock 区域），必然大于
    // `work_area()`，于是下面每条规则都会命中，结果是刚进全屏就被夹回工作区、
    // 表现为「按了 Ctrl+Cmd+F 闪一下就退出来」。菜单项来自 tauri 的默认菜单
    // （`Menu::default` 的 View 子菜单里有 `PredefinedMenuItem::fullscreen`）。
    #[cfg(target_os = "macos")]
    if !crate::mac_window::is_windowed() {
        return;
    }
    if window.is_fullscreen().unwrap_or(false) {
        return;
    }

    /// 防抖：`set_size` / `set_position` 自己又会触发 `Resized`，不挡住会自激。
    ///
    /// 300ms 的依据：写入之后窗口已经合法，下一次 `clamp_rect` 会返回 `None`，
    /// 所以冷却只用于兜住「写入没生效、系统反复报同一个越界」的极端情况。
    ///
    /// 冷却**只在真的要写入时才占用**：一进来就写时间戳的话，每次纯检查也会上锁，
    /// 而切应用回来时 `Focused(true)` 与紧随其后的 `Resized` 只隔几毫秒，第二个
    /// 事件会被自己前一个的冷却吞掉 —— 真正需要修正的往往是第二个。
    const DEBOUNCE: Duration = Duration::from_millis(300);

    static LAST: Mutex<Option<Instant>> = Mutex::new(None);

    let is_cooling = || match LAST.lock() {
        Ok(slot) => (*slot).is_some_and(|prev| prev.elapsed() < DEBOUNCE),
        Err(poison) => (*poison.into_inner()).is_some_and(|prev| prev.elapsed() < DEBOUNCE),
    };
    let stamp = || match LAST.lock() {
        Ok(mut slot) => *slot = Some(Instant::now()),
        Err(poison) => *poison.into_inner() = Some(Instant::now()),
    };

    let work_area = |monitor: tauri::window::Monitor| {
        let area = monitor.work_area();
        (area.size.width != 0 && area.size.height != 0).then_some(Rect {
            x: area.position.x,
            y: area.position.y,
            width: area.size.width,
            height: area.size.height,
        })
    };
    // Unplugging a display can leave AppKit without a current screen for this window.
    let Some(area_rect) = window
        .current_monitor()
        .ok()
        .flatten()
        .and_then(work_area)
        .or_else(|| window.primary_monitor().ok().flatten().and_then(work_area))
    else {
        return;
    };

    // `outer_size` 是 frame（含边框），而 tauri 的 `set_size` 在 macOS 上落到
    // `setContentSize:`（content）。无边框窗口两者通常相等，但只要差 1px，
    // 「按 frame 算目标、按 content 去写」就会写出一个仍然超标的 frame ——
    // 下一次事件再夹再写，变成每 300ms 一次的无限微调（画面会抖）。
    // 所以先量出这个差额，写入时减掉，让**最终 frame** 精确落在工作区内。
    let (Ok(outer), Ok(inner), Ok(pos)) = (
        window.outer_size(),
        window.inner_size(),
        window.outer_position(),
    ) else {
        return;
    };
    let chrome_w = outer.width.saturating_sub(inner.width);
    let chrome_h = outer.height.saturating_sub(inner.height);

    let rect = Rect {
        x: pos.x,
        y: pos.y,
        width: outer.width,
        height: outer.height,
    };

    let Some(fixed) = clamp_rect(rect, area_rect, trigger.allow_snap()) else {
        return;
    };

    // 只有真的要写才占用冷却窗口：纯检查不该影响后续事件。
    #[cfg(target_os = "macos")]
    if !crate::mac_window::is_windowed() {
        return;
    }
    if is_cooling() {
        return;
    }
    stamp();

    log::info!(
        "主窗口越出工作区（{trigger:?}），夹回：{rect:?} -> {fixed:?}（工作区 {area_rect:?}）"
    );
    let _ = window.set_size(PhysicalSize::new(
        fixed.width.saturating_sub(chrome_w),
        fixed.height.saturating_sub(chrome_h),
    ));
    let _ = window.set_position(PhysicalPosition::new(fixed.x, fixed.y));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settle_keeps_waiting_while_events_keep_coming() {
        // 拖拽/全屏动画期间事件连续到来 ⇒ 必须一直推迟，不能「等一次就动手」。
        use std::cell::Cell;
        let epoch = Cell::new(0u64);
        let ticks = Cell::new(0u32);
        let settled_at = wait_until_quiet(
            || {
                ticks.set(ticks.get() + 1);
                // 前三个静置窗口里都还有新事件
                if ticks.get() <= 3 {
                    epoch.set(epoch.get() + 1);
                }
            },
            || epoch.get(),
        );
        assert_eq!(ticks.get(), 4, "必须等到第一个真正安静的窗口");
        assert_eq!(settled_at, 3);
    }

    #[test]
    fn settle_returns_in_one_window_when_already_quiet() {
        use std::cell::Cell;
        let epoch = Cell::new(7u64);
        let ticks = Cell::new(0u32);
        let settled_at = wait_until_quiet(|| ticks.set(ticks.get() + 1), || epoch.get());
        assert_eq!(ticks.get(), 1, "已经安静就不该多等");
        assert_eq!(settled_at, 7);
    }

    #[test]
    fn settle_window_outlasts_a_macos_window_animation() {
        // macOS 的窗口/全屏动画在 250~300ms 内结束。静置窗口短于它的话，动画刚
        // 结束就被写入尺寸，画面会回弹一次。这里只锁下限，不锁具体值。
        assert!(
            SETTLE >= std::time::Duration::from_millis(350),
            "静置窗口 {SETTLE:?} 太短，盖不住窗口动画"
        );
    }
}
