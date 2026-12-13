//! macOS 主窗口的操作状态机。
//!
//! macOS 的原生全屏是异步的：`toggleFullScreen` 发出去之后，窗口要经历
//! will-enter → did-enter 两个通知，期间还在 Space 之间做动画。这段时间里
//! `hide()` / `minimize()` 会把窗口留在已经进入的全屏 Space 上，表现为
//! 「点了关闭，窗口消失但桌面还停在全屏、切不回去」。所以关闭与最小化必须
//! 排队，等全屏退完再执行。
//!
//! [`WindowFlow`] 就是这个队列：`request()` 把用户动作翻译成 [`Effect`]，
//! 不能立刻执行的挂在 `deferred` 里，由原生通知驱动的 `after_transition()`
//! 在正确的时机放出去。状态机本身不碰 AppKit，纯逻辑、全平台可编译可单测；
//! 真正调 NSWindow 的部分在 `appkit`（仅 macOS）。

#[cfg(target_os = "macos")]
mod appkit;
#[cfg(target_os = "macos")]
pub use appkit::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    #[default]
    Windowed,
    Entering,
    Fullscreen,
    Exiting,
}

impl Mode {
    fn transitioning(self) -> bool {
        matches!(self, Self::Entering | Self::Exiting)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::Entering => "entering",
            Self::Fullscreen => "fullscreen",
            Self::Exiting => "exiting",
        }
    }
}

/// 前端能请求的动作。`Hide` 只由后端内部使用（托盘/关闭），不从 IPC 反序列化。
///
/// 跨平台 derive：命令要在所有平台注册（`generate_handler!` 里写 cfg 很脆弱），
/// 非 mac 上只是一个没人调用的空实现。
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    #[serde(skip)]
    Hide,
    Minimize,
    ToggleFullscreen,
    ToggleMaximize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Hide,
    Minimize,
    SetFullscreen(bool),
    ToggleMaximize,
}

#[derive(Default)]
pub struct WindowFlow {
    mode: Mode,
    deferred: Option<Effect>,
    completed: Option<Mode>,
    timed_out: bool,
}

impl WindowFlow {
    /// 收到一个用户动作，返回现在就该执行的效果（`None` = 已排队或忽略）。
    pub fn request(&mut self, action: Action) -> Option<Effect> {
        if self.timed_out {
            // 超时后的显式重试替换上一次请求，否则用户会永远卡在「按了没反应」。
            self.timed_out = false;
            self.cancel_deferred();
        }
        match action {
            Action::Hide | Action::Minimize => {
                // 第一次关闭/最小化拥有这次退出的所有权，包括正在进入全屏期间。
                self.deferred.get_or_insert(match action {
                    Action::Hide => Effect::Hide,
                    _ => Effect::Minimize,
                });
                self.after_transition()
            }
            Action::ToggleFullscreen if !self.mode.transitioning() && self.deferred.is_none() => {
                let enter = self.mode == Mode::Windowed;
                self.mode = if enter { Mode::Entering } else { Mode::Exiting };
                Some(Effect::SetFullscreen(enter))
            }
            Action::ToggleMaximize if self.mode == Mode::Windowed && self.deferred.is_none() => {
                Some(Effect::ToggleMaximize)
            }
            _ => None,
        }
    }

    /// 过渡完成（或本来就不在过渡）时，把排队的动作放出去。
    pub fn after_transition(&mut self) -> Option<Effect> {
        self.deferred?;
        match self.mode {
            Mode::Windowed => self.deferred.take(),
            Mode::Fullscreen => {
                self.mode = Mode::Exiting;
                Some(Effect::SetFullscreen(false))
            }
            Mode::Entering | Mode::Exiting => None,
        }
    }

    pub fn cancel_deferred(&mut self) {
        self.deferred = None;
    }

    /// 原生通知：即将开始进入/退出全屏。
    pub fn observe_start(&mut self, mode: Mode) {
        self.completed = None;
        self.timed_out = false;
        self.mode = mode;
    }

    /// 原生通知：过渡已经完成。先只记下，真正执行放到下一轮 run loop ——
    /// tao 的 delegate 还要在同一轮里恢复 styleMask 与 normal frame。
    pub fn observe_completion(&mut self, mode: Mode) {
        self.completed = Some(mode);
    }

    pub fn finish_observed(&mut self) -> Option<Effect> {
        self.mode = self.completed.take()?;
        self.timed_out = false;
        self.after_transition()
    }

    /// 看门狗：等了 6 秒还没收到原生完成通知，按当前真实状态收场，并允许重试。
    pub fn wait_expired(&mut self, actual: Mode) {
        self.mode = actual;
        self.timed_out = true;
    }
}

/// 前端请求一个窗口动作（mac 专属能力，其它平台是空实现）。
///
/// 命令在所有平台注册：`generate_handler!` 里写 `#[cfg]` 分支很容易漏，而这两个
/// 函数在非 mac 上只是一次无声返回，代价可以忽略。
#[tauri::command]
pub fn mac_main_window_action(window: tauri::WebviewWindow, action: Action) {
    #[cfg(target_os = "macos")]
    appkit::apply_action(window, action);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, action);
}

/// 当前窗口模式：`windowed` / `entering` / `fullscreen` / `exiting`。
#[tauri::command]
pub fn mac_main_window_mode() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        appkit::mode_name()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Mode::Windowed.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_close_waits_for_windowed_and_only_hides_once() {
        let mut flow = WindowFlow {
            mode: Mode::Fullscreen,
            ..Default::default()
        };
        assert_eq!(
            flow.request(Action::Hide),
            Some(Effect::SetFullscreen(false))
        );
        assert_eq!(flow.mode, Mode::Exiting);
        assert_eq!(flow.request(Action::Hide), None);
        assert_eq!(flow.request(Action::Minimize), None);
        flow.mode = Mode::Windowed;
        assert_eq!(flow.after_transition(), Some(Effect::Hide));
        assert_eq!(flow.after_transition(), None);
    }

    #[test]
    fn minimize_requested_while_entering_finishes_both_transitions() {
        let mut flow = WindowFlow::default();
        assert_eq!(
            flow.request(Action::ToggleFullscreen),
            Some(Effect::SetFullscreen(true))
        );
        assert_eq!(flow.request(Action::Minimize), None);
        assert_eq!(flow.request(Action::ToggleFullscreen), None);
        assert_eq!(flow.request(Action::ToggleMaximize), None);
        flow.mode = Mode::Fullscreen;
        assert_eq!(flow.after_transition(), Some(Effect::SetFullscreen(false)));
        flow.mode = Mode::Windowed;
        assert_eq!(flow.after_transition(), Some(Effect::Minimize));
    }

    #[test]
    fn open_panel_supersedes_pending_hide() {
        let mut flow = WindowFlow {
            mode: Mode::Exiting,
            ..Default::default()
        };
        assert_eq!(flow.request(Action::Hide), None);
        flow.cancel_deferred();
        flow.mode = Mode::Windowed;
        assert_eq!(flow.after_transition(), None);
    }

    #[test]
    fn late_exit_after_timeout_consumes_original_action_once() {
        let mut flow = WindowFlow {
            mode: Mode::Fullscreen,
            ..Default::default()
        };
        assert_eq!(
            flow.request(Action::Hide),
            Some(Effect::SetFullscreen(false))
        );
        flow.wait_expired(Mode::Fullscreen);
        flow.observe_completion(Mode::Windowed);
        assert_eq!(flow.finish_observed(), Some(Effect::Hide));
        assert_eq!(flow.mode, Mode::Windowed);
        assert_eq!(flow.finish_observed(), None);
    }

    #[test]
    fn explicit_retry_after_timeout_can_replace_the_previous_action() {
        let mut flow = WindowFlow {
            mode: Mode::Fullscreen,
            ..Default::default()
        };
        assert_eq!(
            flow.request(Action::Hide),
            Some(Effect::SetFullscreen(false))
        );
        flow.wait_expired(Mode::Fullscreen);
        assert_eq!(
            flow.request(Action::Minimize),
            Some(Effect::SetFullscreen(false))
        );
        flow.observe_completion(Mode::Windowed);
        assert_eq!(flow.finish_observed(), Some(Effect::Minimize));
    }

    #[test]
    fn a_new_native_transition_invalidates_a_queued_completion() {
        let mut flow = WindowFlow::default();
        flow.observe_completion(Mode::Windowed);
        flow.observe_start(Mode::Entering);
        assert_eq!(flow.finish_observed(), None);
        assert_eq!(flow.mode, Mode::Entering);
    }

    #[test]
    fn windowed_minimize_and_close_are_immediate() {
        let mut flow = WindowFlow::default();
        assert_eq!(flow.request(Action::Minimize), Some(Effect::Minimize));
        assert_eq!(flow.request(Action::Hide), Some(Effect::Hide));
        assert_eq!(
            flow.request(Action::ToggleMaximize),
            Some(Effect::ToggleMaximize)
        );
    }
}
