//! 托盘图标的状态点。
//!
//! 托盘是软件常驻时用户唯一看得见的入口。窗口关掉之后，tooltip 里的「下次 08:30」
//! 要悬停才看得到，而「正在跑 / 闲着 / 上次失败了」应该是**一眼可见**的。
//!
//! 做法不改美术资源：取当前默认图标的 RGBA，在右下角画一个带描边的抗锯齿圆点。
//! 这样换图标（改 `tauri.conf.json` 的 bundle icon）时状态点自动跟着走，不需要
//! 维护「每个图标 × 每个状态」的一堆图片。

use tauri::image::Image;

/// 托盘要表达的三种状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayStatus {
    /// 空闲：等待下一个执行点
    Idle,
    /// 正在执行任务
    Running,
    /// 上次执行有账号失败
    Error,
}

impl TrayStatus {
    /// 圆点颜色。
    ///
    /// 绿色表「正在进行」、红色表「出过问题」、灰蓝表「没事也没在忙」。
    /// 灰蓝取的是界面里次要文字的色值，保证托盘和主界面观感一致。
    fn rgb(self) -> [u8; 3] {
        match self {
            Self::Idle => [0x64, 0x74, 0x8b],
            Self::Running => [0x22, 0xc5, 0x5e],
            Self::Error => [0xef, 0x44, 0x44],
        }
    }

    /// 稳定的状态码，用于「状态没变就不重画图标」的缓存判断。
    ///
    /// 不用 `as u8`，避免将来调整变体顺序时悄悄改变缓存语义。
    pub fn code(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Running => 1,
            Self::Error => 2,
        }
    }
}

/// 描边色：接近深色背景，保证圆点落在任何底色的图标上都分得清边界。
const OUTLINE: [u8; 3] = [0x0b, 0x10, 0x20];

/// 在图标右下角叠加状态圆点，返回新图。
///
/// 不改原图：调用方可能还持有它做别的事（比如窗口图标）。
pub fn with_status(base: &Image<'_>, status: TrayStatus) -> Image<'static> {
    let (width, height) = (base.width(), base.height());
    let mut rgba = base.rgba().to_vec();

    // 尺寸按比例算，而不是固定像素：图标可能是 32×32（托盘）或 128×128，
    // 固定半径在大图上会小得像看不见。
    let radius = (width.min(height) as f32 * 0.30).max(2.0);
    let center_x = width as f32 - radius - 1.0;
    let center_y = height as f32 - radius - 1.0;

    // 先画一圈深色描边，再画内圈颜色。没有描边时，浅色图标上的绿点几乎看不出边界。
    disc(
        &mut rgba,
        width,
        height,
        center_x,
        center_y,
        radius + 1.0,
        OUTLINE,
    );
    disc(
        &mut rgba,
        width,
        height,
        center_x,
        center_y,
        radius,
        status.rgb(),
    );

    Image::new_owned(rgba, width, height)
}

/// 画实心圆（1px 反锯齿）。
///
/// 不抗锯齿时，半径不到 10 像素的圆点边缘会明显发毛，在托盘那一小块区域里很扎眼。
fn disc(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    center_x: f32,
    center_y: f32,
    radius: f32,
    color: [u8; 3],
) {
    if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
        return;
    }
    let left = (center_x - radius).floor().max(0.0) as u32;
    let right = ((center_x + radius).ceil() as i64).clamp(0, width as i64 - 1) as u32;
    let top = (center_y - radius).floor().max(0.0) as u32;
    let bottom = ((center_y + radius).ceil() as i64).clamp(0, height as i64 - 1) as u32;

    for y in top..=bottom {
        for x in left..=right {
            let dx = x as f32 + 0.5 - center_x;
            let dy = y as f32 + 0.5 - center_y;
            let distance = (dx * dx + dy * dy).sqrt();
            // 覆盖度：完全落在圆内为 1，边缘 1px 内线性衰减到 0
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let index = ((y * width + x) * 4) as usize;
            blend(&mut rgba[index..index + 4], color, coverage);
        }
    }
}

/// 把颜色按覆盖度混合到目标像素上，并把 alpha 拉满（托盘图标不应有半透明）。
fn blend(pixel: &mut [u8], color: [u8; 3], coverage: f32) {
    for (channel, target) in color.iter().enumerate() {
        let existing = pixel[channel] as f32;
        let mixed = *target as f32 * coverage + existing * (1.0 - coverage);
        pixel[channel] = mixed.round().clamp(0.0, 255.0) as u8;
    }
    pixel[3] = 255;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一张纯色画布，便于精确判断「哪里被画了、哪里没动」。
    fn canvas(width: u32, height: u32) -> Image<'static> {
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for chunk in rgba.chunks_exact_mut(4) {
            chunk.copy_from_slice(&[0xaa, 0xaa, 0xaa, 0xff]);
        }
        Image::new_owned(rgba, width, height)
    }

    fn pixel_at(image: &Image<'_>, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * image.width() + x) * 4) as usize;
        let slice = &image.rgba()[index..index + 4];
        [slice[0], slice[1], slice[2], slice[3]]
    }

    #[test]
    fn keeps_original_size() {
        let base = canvas(32, 32);
        let out = with_status(&base, TrayStatus::Running);
        assert_eq!(out.width(), 32);
        assert_eq!(out.height(), 32);
        assert_eq!(out.rgba().len(), 32 * 32 * 4);
    }

    #[test]
    fn does_not_mutate_the_source_image() {
        // 原图被别处复用（窗口图标），叠加状态不能把它改花
        let base = canvas(32, 32);
        let before = base.rgba().to_vec();
        let _ = with_status(&base, TrayStatus::Error);
        assert_eq!(base.rgba(), before.as_slice());
    }

    #[test]
    fn dot_is_drawn_at_the_bottom_right() {
        let base = canvas(32, 32);
        let out = with_status(&base, TrayStatus::Running);
        // 圆点中心约在 (32-9.6-1, 同左) ≈ (21.4, 21.4)
        let center = pixel_at(&out, 21, 21);
        assert!(
            center[1] > center[0] && center[1] > 150,
            "圆点中心应是绿色，实际 {center:?}"
        );
        // 左上角必须保持原样，否则说明画错位置覆盖了图标主体
        assert_eq!(pixel_at(&out, 3, 3), [0xaa, 0xaa, 0xaa, 0xff]);
    }

    #[test]
    fn three_statuses_produce_different_pixels() {
        let base = canvas(32, 32);
        let idle = pixel_at(&with_status(&base, TrayStatus::Idle), 21, 21);
        let running = pixel_at(&with_status(&base, TrayStatus::Running), 21, 21);
        let error = pixel_at(&with_status(&base, TrayStatus::Error), 21, 21);
        assert_ne!(idle, running);
        assert_ne!(idle, error);
        assert_ne!(running, error);
    }

    #[test]
    fn error_status_is_red_dominant() {
        // 方向性断言：红色分量必须明显高于绿蓝，否则「红点」实际看不出来是红的
        let base = canvas(32, 32);
        let px = pixel_at(&with_status(&base, TrayStatus::Error), 21, 21);
        assert!(
            px[0] > px[1] + 60 && px[0] > px[2] + 60,
            "红点应红色占优，实际 {px:?}"
        );
    }

    #[test]
    fn tiny_icon_still_gets_a_visible_dot() {
        // 16×16 是托盘常见尺寸，半径按比例会算到 4.8，仍必须画出东西
        let base = canvas(16, 16);
        let out = with_status(&base, TrayStatus::Error);
        let any_changed = out
            .rgba()
            .chunks_exact(4)
            .any(|p| p[0] != 0xaa || p[1] != 0xaa || p[2] != 0xaa);
        assert!(any_changed, "16×16 图标上也必须画出状态点");
    }

    #[test]
    fn out_of_bounds_disc_is_ignored() {
        // 防御：半径给到画布外时不能 panic（切片越界会让整个托盘初始化失败）
        let mut rgba = vec![0u8; 4 * 4 * 4];
        disc(&mut rgba, 4, 4, 100.0, 100.0, 50.0, [255, 0, 0]);
        assert!(rgba.iter().all(|b| *b == 0), "完全在画布外不应写入任何像素");
    }
}
