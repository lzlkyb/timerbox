//! 系统通知：只在「有账号失败」时打扰用户。
//! 成功静默——托盘标题和界面已经能看到结果，每天弹三次成功通知只会让人关掉它。
//!
//! 标题带任务名：多任务后托盘/通知里只说「执行失败」，分不清是刷步还是签到。

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// 签到结果通知。只在该让人知道的结论上调用（待核实、需重新授权、站点异常、失败）。
///
/// 标题带站点与结论，正文带脱敏账号和原因：用户在通知里就要能分清
/// 「哪个站点出了什么事」，不必打开应用再看一遍。
pub fn checkin(app: &AppHandle, result: &crate::checkin::CheckinResult, trigger: &str) {
    let title = format!("TimerBox · {} · {}", result.site, result.outcome.label());
    let via = if result.login_method.is_empty() {
        String::new()
    } else {
        format!("（{}）", result.login_method)
    };
    let body = format!(
        "{}{via} · {} · {trigger}",
        result.account,
        result.outcome.detail()
    );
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
