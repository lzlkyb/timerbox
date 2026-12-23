//! 系统通知：只在「有账号失败」时打扰用户。
//! 成功静默——托盘标题和界面已经能看到结果，每天弹三次成功通知只会让人关掉它。
//!
//! 标题带任务名：多任务后托盘/通知里只说「执行失败」，分不清是刷步还是签到。

use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

// 任务完成和重启核实均可在主窗口关闭时发生，以后端持久化偏好为准。
fn enabled(app: &AppHandle) -> bool {
    app.state::<crate::app_state::AppState>()
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .task_notifications
}

/// 签到结果通知。只在该让人知道的结论上调用（待核实、需重新授权、站点异常、失败）。
///
/// 锁屏只展示状态，账号、站点回执和读数留在应用内。
pub fn checkin(app: &AppHandle, result: &crate::checkin::CheckinResult, trigger: &str) {
    if !enabled(app) {
        return;
    }
    let title = format!("TimerBox · {} · {}", result.site, result.outcome.label());
    let body = format!("{trigger} · 请在执行日志查看详情");
    match app
        .notification()
        .builder()
        .title(title)
        .body(body.clone())
        .show()
    {
        Ok(()) => log::info!("通知已发送: {body}"),
        Err(e) => log::warn!("通知发送失败: {e}"),
    }
}

pub fn failure(app: &AppHandle, task_name: &str, trigger: &str, success: usize, failed: usize) {
    if !enabled(app) {
        return;
    }
    let title = format!("TimerBox · {} 失败", task_name);
    let body = format!(
        "{} · 成功 {} / 失败 {}，请在执行日志查看详情",
        trigger, success, failed
    );
    // 通知失败不能影响主流程（系统关掉了通知权限时会直接报错）
    match app
        .notification()
        .builder()
        .title(title)
        .body(body.clone())
        .show()
    {
        Ok(()) => log::info!("通知已发送: [{task_name}] {body}"),
        Err(e) => log::warn!("通知发送失败: {e}"),
    }
}
