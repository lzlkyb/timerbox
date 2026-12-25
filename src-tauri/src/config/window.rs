use super::*;

/// 窗口尺寸下限，必须与 `tauri.conf.json` 的 `minWidth/minHeight` 一致。
/// 两处不同步的后果：记住的尺寸小于允许的最小值时，窗口被系统钳住，
/// 而配置里仍存着那个小值，用户每次打开都要重新拉一次。
pub const MIN_WIN_W: u32 = 720;

pub const MIN_WIN_H: u32 = 560;

/// 上限只用于拦脏数据（显示器拔掉后可能留下 8000 宽的残值）。
pub const MAX_WIN_W: u32 = 10_000;

pub const MAX_WIN_H: u32 = 10_000;

/// 窗口尺寸与位置。
///
/// 不放进独立的窗口状态文件，是为了复用配置现有的加密 + 原子写 + 损坏留档：
/// 单独维护一份 JSON 就得多写一遍这三件事，而且窗口状态与配置不同步时
/// 更难判断哪份是新的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPrefs {
    pub width: u32,
    pub height: u32,
    /// 屏幕绝对坐标；`None` 表示交给系统居中（首次启动）
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub maximized: bool,
    /// 新版关窗后即使手动调回 980×760，也不再将它当作旧版默认尺寸。
    #[serde(default)]
    pub wide_default_applied: bool,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            x: None,
            y: None,
            maximized: false,
            wide_default_applied: true,
        }
    }
}

pub(super) fn default_min() -> u32 {
    18000
}

pub(super) fn default_max() -> u32 {
    25000
}

pub(super) fn default_times() -> Vec<String> {
    vec!["08:30".into(), "12:39".into(), "22:49".into()]
}

pub(super) fn default_gap() -> u64 {
    15
}

pub(super) fn default_jitter() -> u32 {
    10
}

pub(super) fn default_weekdays() -> Vec<u32> {
    vec![0, 1, 2, 3, 4, 5, 6]
}
