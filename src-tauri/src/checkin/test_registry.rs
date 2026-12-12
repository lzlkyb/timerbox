//! 仅测试编译的临时模板登记处。
//!
//! 端到端测试要造一个跑在回环地址上的模拟站点，它的模板不能进生产注册表，
//! 所以单独放一份可增删的内存表。生产二进制里没有这个模块。

use super::template::{Action, SiteTemplate, StatusQuery};

static EXTRA: std::sync::OnceLock<std::sync::Mutex<Vec<&'static SiteTemplate>>> =
    std::sync::OnceLock::new();

fn slot() -> &'static std::sync::Mutex<Vec<&'static SiteTemplate>> {
    EXTRA.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn lock() -> std::sync::MutexGuard<'static, Vec<&'static SiteTemplate>> {
    slot().lock().unwrap_or_else(|e| e.into_inner())
}

/// 登记一个测试模板。用完必须 [`unregister`]，否则后面的测试会查到别人的站点。
pub fn register(tpl: &'static SiteTemplate) {
    lock().push(tpl);
}

pub fn unregister(tpl: &'static SiteTemplate) {
    lock().retain(|t| !std::ptr::eq(*t, tpl));
}

pub fn find(id: &str) -> Option<&'static SiteTemplate> {
    lock().iter().copied().find(|t| t.id == id)
}

/// 测试用的 New API 站点：独立签到接口 + 状态回查，是云端执行得了的那一类。
/// 只存在于测试代码里，不进注册表。`status_api` 是回查状态的接口。
pub fn api_checkin_site(status_api: &str) -> SiteTemplate {
    SiteTemplate {
        id: "custom:relay.example".into(),
        version: 1,
        label: "Relay".into(),
        origin: "https://relay.example".into(),
        alt_origins: Vec::new(),
        hosts: vec!["relay.example".into()],
        login_path: "/login".into(),
        self_api: "/api/user/self".into(),
        identity_id: "id".into(),
        identity_name: "display_name".into(),
        logout_api: "/api/user/logout".into(),
        logout_clear_keys: vec!["user".into()],
        action: Action::Click {
            page: "/console".into(),
            button_text: "签到".into(),
            action_api: "/api/user/checkin".into(),
            receipt_field: "quota_awarded".into(),
            status: StatusQuery {
                api: status_api.into(),
                done_field: "stats.checked_in_today".into(),
            },
        },
        methods: vec![super::template::provider("github").unwrap()],
        balance: None,
    }
}
