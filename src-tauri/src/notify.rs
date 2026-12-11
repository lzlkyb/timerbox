//! 系统通知：只在「有账号失败」时打扰用户。
//! 成功静默——托盘标题和界面已经能看到结果，每天弹三次成功通知只会让人关掉它。
//!
//! 标题带任务名：多任务后托盘/通知里只说「执行失败」，分不清是刷步还是签到。

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

pub fn failure(
    app: &AppHandle,
    task_name: &str,
    trigger: &str,
    success: usize,
    failed: usize,
    first_error: &str,
) {
    let title = format!("TimerBox · {} 失败", task_name);
    let body = if first_error.is_empty() {
        format!("{} · 成功 {} / 失败 {}", trigger, success, failed)
    } else {
        format!(
            "{} · 成功 {} / 失败 {}｜{}",
            trigger, success, failed, first_error
        )
    };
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
