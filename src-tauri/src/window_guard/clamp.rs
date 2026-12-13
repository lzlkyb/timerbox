//! 窗口几何自愈（纯函数部分）。
//!
//! # 为什么需要它
//!
//! 主窗口在 macOS 上用的是「原生标题栏覆盖」（`decorations: true` +
//! `TitleBarStyle::Overlay`），tao 对它的最大化走 `zoom:`，但 `is_maximized()`
//! 只能比较「frame 尺寸 == visibleFrame 尺寸」。`visibleFrame` 会随 Dock 显隐、
//! 菜单栏、台前调度、显示器配置变化而变（Apple 文档明确要求不要缓存），这个
//! 比对就会翻成 false —— 「当前是最大化」这个事实在上层彻底丢失。
//!
//! 用户能看到的结果：点最大化 → 窗口铺满 → 切到别的应用再回来 → 窗口比工作区
//! 还大，自绘标题栏的按钮被推出屏幕右上角，点不到「还原」。
//!
//! # 做法
//!
//! 在 `Resized` / `Focused(true)` 之后复核一次几何：尺寸超出工作区就夹回工作区，
//! 整块跑出工作区就居中拉回。**只做「收」，不做「摆」** —— 正常尺寸的窗口即使
//! 贴着边缘也不动，避免抢用户正在做的拖拽。
//!
//! ## 为什么「铺满态归位」只在焦点回来时做
//!
//! 「尺寸正好等于工作区、位置却偏了」这一类必须单独处理（见 [`clamp_rect`] 第 1
//! 条），但它的修正动作是**移动窗口**，而 `Resized` 恰恰是窗口几何最不稳定的时刻
//! —— 拖边框、系统换屏、台前调度收缩全在这条路上，此刻挪窗口会跟用户/系统的操作
//! 抢方向盘。焦点回来则不同：那一刻用户没有在操作窗口几何，正是该纠正的时候。
//!
//! 于是按触发来源分流（[`Trigger`]）：
//!
//! | 触发 | 尺寸超标 | 铺满但偏移 | 整块跑丢 |
//! |---|---|---|---|
//! | `Resize` | 收 | **不动** | 救 |
//! | `Focus`  | 收 | 摆回原点 | 救 |
//!
//! 缺的那一格不会漏：铺满态被摆歪的路径（切应用回来、台前调度、Space 切换）都会
//! 让窗口重新获得焦点，必然走到 `Focus`。
//!
//! 这里只放纯函数与判定，写窗口的那一半在 [`super::runtime`]：纯函数全平台编译，
//! 在 Windows 上也能跑单测。

/// 物理像素矩形（屏幕坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }
}

/// 两个矩形是否有重叠（边缘相接不算重叠）。
fn intersects(a: Rect, b: Rect) -> bool {
    // 括号是必需的：`a.x as i64 < ...` 会被解析成 turbofish 的起点。
    (a.x as i64) < b.right()
        && (b.x as i64) < a.right()
        && (a.y as i64) < b.bottom()
        && (b.y as i64) < a.bottom()
}

/// 在工作区内居中摆放（只用于「整块跑丢」的兜底）。
fn centered(width: u32, height: u32, area: Rect) -> Rect {
    let x = area.x as i64 + (area.width as i64 - width as i64) / 2;
    let y = area.y as i64 + (area.height as i64 - height as i64) / 2;
    Rect {
        x: x as i32,
        y: y as i32,
        width,
        height,
    }
}

/// 复核触发来源。决定「铺满但偏移」这一格要不要动手（见模块头注释的表格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// 窗口尺寸刚变化：拖边框、系统改 frame、点最大化。
    Resize,
    /// 焦点回到主窗口：切应用回来、台前调度、切换 Space。
    Focus,
}

impl Trigger {
    /// 是否要「等窗口先静下来」再动手（见 [`super::runtime::guard`] 的静置窗口）。
    ///
    /// 只对 `Resize` 要求：拖动边框与全屏动画期间尺寸每帧都在变，此时写入会打断
    /// 动画。`Focus` 不能等——切应用回来可能只有这一个事件，也没有后续事件能证明
    /// 「已经静下来」，必须当场修。
    pub fn needs_settle(self) -> bool {
        matches!(self, Self::Resize)
    }

    /// 是否允许把「铺满工作区但位置偏了」的窗口摆回工作区原点。
    ///
    /// 只有 `Focus` 允许。`Resize` 期间用户可能正在拖边框 / 系统正在换屏，此时
    /// 移动窗口会跟正在进行的操作打架；而且那种场景下尺寸本身就在变，铺满这一
    /// 格基本不会命中，让出这一格几乎不损失覆盖。
    pub fn allow_snap(self) -> bool {
        matches!(self, Self::Focus)
    }
}

/// 把窗口矩形夹回工作区；**已经合法时返回 `None`**（调用方据此跳过写入）。
///
/// 三条规则，按顺序：
/// 1. 尺寸铺满工作区（最大化态）但位置没贴合 → 摆回工作区左上角
///    （仅 `allow_snap` 为真时；理由见 [`Trigger::allow_snap`]）；
/// 2. 尺寸超出工作区 → 缩到工作区尺寸，并把右下角压回工作区内；
/// 3. 尺寸合法但整块与工作区不相交 → 居中拉回。
///
/// 为什么第 1 条必须单独列：最大化态的尺寸本来就等于工作区，只要位置偏出一点，
/// 右边和底部就一起溢出——而自绘标题栏的按钮正在右上角。这种情况尺寸检查
/// 完全看不出来，`intersects` 又会判成「还看得见」而放过，于是按钮永远点不到。
///
/// 为什么不担心第 1 条打断用户：一个恰好铺满工作区的窗口被拖偏，用户拿到的仍是
/// 「铺满」这个唯一合理的结果；而且尺寸变了会立刻退出这条规则。真正会打架的是
/// 「拖动过程中」——所以这一条被 `allow_snap` 限定在焦点事件上。
///
/// 为什么第 3 条只在「完全不相交」时触发：窗口被拖到屏幕边缘、甚至一多半在屏外，
/// 都是用户有意的操作（macOS 也允许），把它拽回中间会打断人。只有整块看不见
/// （拔掉外接屏后窗口留在已消失的坐标上）才必须救。
pub fn clamp_rect(rect: Rect, area: Rect, allow_snap: bool) -> Option<Rect> {
    /// 铺满判定容差（物理像素）。tao 写的是 visibleFrame 原值，理论上精确相等，
    /// 留 2px 只为吸收取整误差。
    const FILL_TOL: u32 = 2;

    let too_wide = rect.width > area.width;
    let too_tall = rect.height > area.height;

    if !too_wide && !too_tall {
        if allow_snap {
            // 铺满工作区 = 用户认知里的「最大化」，位置必须与工作区原点重合
            let fills = rect.width.abs_diff(area.width) <= FILL_TOL
                && rect.height.abs_diff(area.height) <= FILL_TOL;
            if fills && (rect.x != area.x || rect.y != area.y) {
                return Some(Rect {
                    x: area.x,
                    y: area.y,
                    width: rect.width,
                    height: rect.height,
                });
            }
        }
        if intersects(rect, area) {
            return None;
        }
        return Some(centered(rect.width, rect.height, area));
    }

    let width = rect.width.min(area.width);
    let height = rect.height.min(area.height);
    let mut x = rect.x;
    let mut y = rect.y;

    // 右下角不得越过工作区边界（这是「按钮被推出屏幕」的直接原因）
    if x as i64 + width as i64 > area.right() {
        x = (area.right() - width as i64) as i32;
    }
    if y as i64 + height as i64 > area.bottom() {
        y = (area.bottom() - height as i64) as i32;
    }
    // 左上角不得早于工作区原点（否则标题栏跑到菜单栏下面）
    if x < area.x {
        x = area.x;
    }
    if y < area.y {
        y = area.y;
    }

    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

#[cfg(test)]
#[path = "clamp_tests.rs"]
mod tests;
