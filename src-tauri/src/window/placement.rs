use super::{MIN_WIN_H, MIN_WIN_W, PhysicalPosition, PhysicalSize, WindowPrefs};
use tauri::LogicalSize;

/// 只换算内置的逻辑尺寸。已保存的尺寸和工作区均为物理像素。
pub(super) fn resolve(
    prefs: &WindowPrefs,
    scale: f64,
    origin: PhysicalPosition<i32>,
    available: PhysicalSize<u32>,
    restore_position: bool,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let saved = PhysicalSize::new(prefs.width, prefs.height);
    let legacy = LogicalSize::new(980, 760).to_physical::<u32>(scale);
    let use_default =
        prefs.x.zip(prefs.y).is_none() || (!prefs.wide_default_applied && saved == legacy);
    let preferred = if use_default {
        let defaults = WindowPrefs::default();
        LogicalSize::new(defaults.width, defaults.height).to_physical(scale)
    } else {
        saved
    };
    let minimum = LogicalSize::new(MIN_WIN_W, MIN_WIN_H).to_physical::<u32>(scale);
    // 默认窗口四周留出 8 个逻辑像素供拖动，窄屏优先保留最小可用尺寸。
    let margin = if use_default {
        (16.0 * scale).round() as u32
    } else {
        0
    };
    let axis = |start: i32, space: u32, wanted: u32, min: u32, pos: Option<i32>| {
        let size = wanted.min(space.saturating_sub(margin)).max(min.min(space));
        let slack = space.saturating_sub(size) as i32;
        let position = match pos {
            Some(p) if restore_position && !use_default => {
                p.clamp(start, start.saturating_add(slack))
            }
            _ => start.saturating_add(slack / 2),
        };
        (position, size)
    };
    let (x, width) = axis(
        origin.x,
        available.width,
        preferred.width,
        minimum.width,
        prefs.x,
    );
    let (y, height) = axis(
        origin.y,
        available.height,
        preferred.height,
        minimum.height,
        prefs.y,
    );
    (
        PhysicalPosition::new(x, y),
        PhysicalSize::new(width, height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_launch_respects_taskbar_and_scaling() {
        let start = PhysicalPosition::new(0, 0);
        let prefs = WindowPrefs::default();
        let layout = |dpi, w, h| resolve(&prefs, dpi, start, PhysicalSize::new(w, h), false);
        assert_eq!(
            layout(1.25, 1920, 1020),
            (
                PhysicalPosition::new(160, 10),
                PhysicalSize::new(1600, 1000)
            )
        );
        assert_eq!(
            layout(1.0, 1366, 728),
            (PhysicalPosition::new(43, 8), PhysicalSize::new(1280, 712))
        );
        assert_eq!(
            layout(1.5, 1920, 1008),
            (PhysicalPosition::new(12, 12), PhysicalSize::new(1896, 984))
        );
        assert_eq!(layout(2.0, 1366, 720).1, PhysicalSize::new(1366, 720));
    }

    #[test]
    fn only_upgrade_old_default_once() {
        let mut prefs: WindowPrefs = serde_json::from_str(
            r#"{"x":-1800,"y":30,"width":1225,"height":950,"maximized":false}"#,
        )
        .unwrap();
        let layout = |p: &WindowPrefs| {
            resolve(
                p,
                1.25,
                PhysicalPosition::new(-1920, 0),
                PhysicalSize::new(1920, 1020),
                true,
            )
        };
        assert_eq!(layout(&prefs).1, PhysicalSize::new(1600, 1000));
        prefs.width = 1230;
        assert_eq!(
            layout(&prefs),
            (
                PhysicalPosition::new(-1800, 30),
                PhysicalSize::new(1230, 950)
            )
        );
        prefs.width = 1225;
        prefs.wide_default_applied = true;
        assert_eq!(layout(&prefs).1, PhysicalSize::new(1225, 950));
    }

    #[test]
    fn restore_after_monitor_is_removed() {
        let prefs = WindowPrefs {
            x: Some(2300),
            y: Some(240),
            width: 1700,
            height: 650,
            ..WindowPrefs::default()
        };
        let result = resolve(
            &prefs,
            1.0,
            PhysicalPosition::new(0, 20),
            PhysicalSize::new(1366, 730),
            false,
        );
        assert_eq!(
            result,
            (PhysicalPosition::new(0, 60), PhysicalSize::new(1366, 650))
        );
    }
}
