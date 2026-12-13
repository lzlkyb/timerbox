//! 窗口几何自愈：把越出工作区的窗口夹回来。
//!
//! 分两半：
//! - [`clamp`]：纯判定函数，全平台编译、可单测（Windows 上就能跑）；
//! - [`runtime`]：读窗口现场并写回，只由 macOS 的窗口事件调用。
//!
//! 为什么需要：macOS 的自绘标题栏窗口在全屏/台前调度/换屏之后会被系统摆到
//! 工作区外，右上角的按钮跟着跑出屏幕。完整背景见 [`clamp`] 模块头注释。

pub mod clamp;
pub mod runtime;

pub use clamp::{Rect, Trigger, clamp_rect};
pub use runtime::guard;
