//! 系统通知：只在「有账号失败」时打扰用户。
//! 成功静默——托盘标题和界面已经能看到结果，每天弹三次成功通知只会让人关掉它。

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

const TITLE: &str = "stepbot 刷步失败";

pub fn failure(app: &AppHandle, trigger: &str, success: usize, failed: usize, first_error: &str) {
    let body = if first_error.is_empty() {
        format!("{} · 成功 {} / 失败 {}", trigger, success, failed)
    } else {
        format!("{} · 成功 {} / 失败 {}｜{}", trigger, success, failed, first_error)
    };
    // 通知失败不能影响刷步主流程（系统关掉了通知权限时会直接报错）
    match app.notification().builder().title(TITLE).body(body.clone()).show() {
        Ok(()) => eprintln!("[notify] 已发送: {body}"),
        Err(e) => eprintln!("[notify] 发送失败: {e}"),
    }
}
