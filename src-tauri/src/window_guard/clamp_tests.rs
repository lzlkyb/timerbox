//! [`super`](super) 的几何夹取单测。
//!
//! 单独成文件是为了让 `clamp.rs` 留在 400 行红线内（实现与用例各占一半）。

use super::*;

/// 典型 14 寸 MacBook：菜单栏 25pt、Dock 在下方。
const AREA: Rect = Rect {
    x: 0,
    y: 25,
    width: 1440,
    height: 775,
};

#[test]
fn a_normal_window_larger_than_the_new_display_in_both_dimensions_is_recovered() {
    let old_frame = Rect {
        x: 1350,
        y: -100,
        width: 1440,
        height: 900,
    };
    let smaller_work_area = Rect {
        x: 0,
        y: 25,
        width: 1280,
        height: 723,
    };
    assert_eq!(
        clamp_rect(old_frame, smaller_work_area, false),
        Some(smaller_work_area)
    );
}

#[test]
fn inside_work_area_is_untouched() {
    let rect = Rect {
        x: 100,
        y: 100,
        width: 800,
        height: 600,
    };
    assert_eq!(clamp_rect(rect, AREA, true), None);
}

#[test]
fn exactly_work_area_is_untouched() {
    // 最大化后的状态：四条边都贴住工作区。它不能被当成「越界」再修一次，
    // 否则每次切应用回来都会重复 set_size，画面会抖。
    assert_eq!(clamp_rect(AREA, AREA, true), None);
}

#[test]
fn wider_than_work_area_is_shrunk_and_pulled_left() {
    let rect = Rect {
        x: 0,
        y: 25,
        width: 1443,
        height: 775,
    };
    let fixed = clamp_rect(rect, AREA, true).expect("应当修正");
    assert_eq!(fixed.width, 1440);
    assert_eq!(fixed.height, 775);
    assert_eq!(fixed.x, 0);
    assert_eq!(fixed.y, 25);
}

#[test]
fn taller_than_work_area_is_pulled_up() {
    let rect = Rect {
        x: 100,
        y: 200,
        width: 1000,
        height: 800,
    };
    let fixed = clamp_rect(rect, AREA, true).expect("应当修正");
    assert_eq!(fixed.height, 775);
    assert_eq!(fixed.y, 25);
    assert_eq!(fixed.x, 100, "宽度没超，横向位置不该被动");
}

#[test]
fn oversize_both_axes_is_clamped_to_area() {
    let rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1200,
    };
    let fixed = clamp_rect(rect, AREA, true).expect("应当修正");
    assert_eq!(fixed.width, 1440);
    assert_eq!(fixed.height, 775);
    assert_eq!((fixed.x, fixed.y), (0, 25));
}

#[test]
fn fully_offscreen_is_centered() {
    let rect = Rect {
        x: 3000,
        y: 2000,
        width: 800,
        height: 600,
    };
    let fixed = clamp_rect(rect, AREA, true).expect("应当拉回");
    assert_eq!(fixed.width, 800);
    assert_eq!(fixed.height, 600);
    assert_eq!(fixed.x, (1440 - 800) / 2);
    assert_eq!(fixed.y, 25 + (775 - 600) / 2);
}

#[test]
fn partially_offscreen_but_visible_is_left_alone() {
    // 用户故意拖到左边露出半截：看得见就不抢
    let rect = Rect {
        x: -400,
        y: 100,
        width: 800,
        height: 600,
    };
    assert_eq!(clamp_rect(rect, AREA, true), None);
}

#[test]
fn negative_origin_monitor_is_not_treated_as_overflow() {
    let area = Rect {
        x: -1512,
        y: 0,
        width: 1512,
        height: 900,
    };
    let rect = Rect {
        x: -1512,
        y: 0,
        width: 1512,
        height: 900,
    };
    assert_eq!(clamp_rect(rect, area, true), None);
}

#[test]
fn fills_work_area_but_offset_is_snapped_back() {
    // 用户报的那一类：尺寸正好等于工作区，但被系统平移了一段 —— 尺寸检查
    // 完全看不出来，右边和底部却一起溢出，右上角的自绘按钮点不到。
    let rect = Rect {
        x: -60,
        y: 25,
        width: 1440,
        height: 775,
    };
    let fixed = clamp_rect(rect, AREA, true).expect("铺满态必须摆回工作区原点");
    assert_eq!((fixed.x, fixed.y), (0, 25));
    assert_eq!((fixed.width, fixed.height), (1440, 775));
}

#[test]
fn filled_but_offset_is_left_alone_on_resize() {
    // 同一个矩形，`Resize` 路径必须一点都不动：拖边框、换屏、台前调度收缩
    // 全挤在这条事件上，此刻挪窗口等于跟用户/系统抢方向盘。
    let rect = Rect {
        x: -60,
        y: 25,
        width: 1440,
        height: 775,
    };
    assert_eq!(clamp_rect(rect, AREA, false), None);
}

#[test]
fn oversize_is_shrunk_even_without_snap() {
    let rect = Rect {
        x: 0,
        y: 25,
        width: 1600,
        height: 900,
    };
    let fixed = clamp_rect(rect, AREA, false).expect("Resize 也必须收尺寸");
    assert_eq!((fixed.width, fixed.height), (1440, 775));
}

#[test]
fn offscreen_is_still_rescued_without_snap() {
    let rect = Rect {
        x: 3000,
        y: 2000,
        width: 800,
        height: 600,
    };
    let fixed = clamp_rect(rect, AREA, false).expect("整块不可见必须拉回");
    assert_eq!((fixed.width, fixed.height), (800, 600));
    assert_eq!(fixed.x, (1440 - 800) / 2);
}

#[test]
fn trigger_separates_resize_from_focus() {
    assert!(Trigger::Resize.needs_settle());
    assert!(!Trigger::Resize.allow_snap());
    assert!(!Trigger::Focus.needs_settle());
    assert!(Trigger::Focus.allow_snap());
}

#[test]
fn nearly_filling_but_visibly_smaller_is_left_alone() {
    let rect = Rect {
        x: 200,
        y: 100,
        width: 1200,
        height: 700,
    };
    assert_eq!(clamp_rect(rect, AREA, true), None);
}

#[test]
fn one_pixel_overflow_is_still_corrected() {
    let rect = Rect {
        x: 0,
        y: 25,
        width: 1441,
        height: 775,
    };
    let fixed = clamp_rect(rect, AREA, true).expect("应当修正");
    assert_eq!(fixed.width, 1440);
    assert_eq!(fixed.x, 0);
}
