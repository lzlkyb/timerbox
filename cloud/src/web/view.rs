use super::*;

// 两台设备可从同一份本地配置恢复。历史记录失去设备关联时不能猜另一台的名称。
pub(super) fn task_names<'a>(
    tasks: impl IntoIterator<Item = &'a crate::models::Task>,
) -> impl Fn(Option<i64>, &str) -> String {
    let names: std::collections::HashMap<_, _> = tasks
        .into_iter()
        .map(|t| ((t.device_id, t.local_id.as_str()), t.name.as_str()))
        .collect();
    move |device, id| names.get(&(device, id)).copied().unwrap_or(id).to_owned()
}

#[derive(Template)]
#[template(path = "login.html")]
pub(super) struct LoginView {
    pub(super) csrf: String,
    pub(super) email: String,
    pub(super) error: String,
    pub(super) registration_open: bool,
    /// 明文连接时为 true，页面顶部显示「密码会明文传输」的警告。
    pub(super) insecure: bool,
}

#[derive(Template)]
#[template(path = "forgot.html")]
pub(super) struct ForgotView {
    pub(super) csrf: String,
    pub(super) email: String,
    pub(super) error: String,
}

#[derive(Template)]
#[template(path = "join.html")]
pub(super) struct JoinView {
    pub(super) csrf: String,
    pub(super) code: String,
    pub(super) email: String,
    pub(super) error: String,
}

pub(super) struct TaskRow {
    pub(super) local_id: String,
    /// 任务类型的中文展示名
    pub(super) kind_label: String,
    pub(super) name: String,
    pub(super) executor: String,
    pub(super) enabled: bool,
    pub(super) updated: String,
    /// 0 表示没有可用设备，界面不显示「立即执行」
    pub(super) device_id: i64,
    pub(super) device: String,
    pub(super) cloud: bool,
}

pub(super) struct JobRow {
    pub(super) task: String,
    pub(super) day: String,
    pub(super) status: String,
    pub(super) detail: String,
    pub(super) at: String,
}

pub(super) struct CredRow {
    pub(super) kind_id: String,
    pub(super) kind: String,
    pub(super) subject: String,
    pub(super) label: String,
    pub(super) origin: String,
    pub(super) fingerprint: String,
    /// 上传它的设备：这份凭据属于哪台电脑，撤销时也按它删
    pub(super) device_id: i64,
    pub(super) device: String,
}

pub(super) struct RunRow {
    pub(super) time: String,
    pub(super) task: String,
    pub(super) site: String,
    pub(super) outcome: String,
    pub(super) detail: String,
}

#[derive(Template)]
#[template(path = "dashboard.html")]
pub(super) struct DashboardView {
    pub(super) csrf: String,
    pub(super) email: String,
    pub(super) is_admin: bool,
    pub(super) tasks: Vec<TaskRow>,
    pub(super) runs: Vec<RunRow>,
    pub(super) task_count: i64,
    pub(super) runs_today: i64,
    pub(super) runs_total: i64,
    pub(super) device_count: i64,
    pub(super) jobs: Vec<JobRow>,
    pub(super) creds: Vec<CredRow>,
}

pub(super) struct TenantRow {
    pub(super) id: i64,
    pub(super) email: String,
    pub(super) role: String,
    /// 已翻译的中文状态
    pub(super) status: String,
    /// 注册来源中文名（开放注册 / 邀请注册 / 管理员创建）
    pub(super) source: String,
    /// 原始状态是否为正常（用于决定显示「封禁」还是「解封」）
    pub(super) active: bool,
    pub(super) created: String,
}

pub(super) struct AdminTrendRow {
    pub(super) day: String,
    pub(super) tenants: i64,
    pub(super) runs: i64,
    pub(super) successful: i64,
    pub(super) failed: i64,
    pub(super) run_width: i64,
    pub(super) tenant_width: i64,
}

pub(super) struct AdminSiteRow {
    pub(super) site: String,
    pub(super) used: i64,
    pub(super) cap: i64,
    pub(super) usage_width: i64,
    /// 已翻译的中文状态
    pub(super) status: String,
}

pub(super) struct AdminWorkerRow {
    /// 已翻译的中文名称
    pub(super) name: String,
    pub(super) up: bool,
    pub(super) restarts: u64,
    pub(super) errors: u64,
    pub(super) last_poll_seconds: Option<u64>,
}

#[derive(Template)]
#[template(path = "admin.html")]
pub(super) struct AdminView {
    pub(super) uptime: String,
    pub(super) migration: i64,
    pub(super) version: &'static str,
    pub(super) built_at: String,
    pub(super) changelog: &'static str,
    pub(super) csrf: String,
    pub(super) email: String,
    pub(super) tenants: Vec<TenantRow>,
    pub(super) stats: crate::admin::AdminStats,
    pub(super) trends: Vec<AdminTrendRow>,
    pub(super) sites: Vec<AdminSiteRow>,
    pub(super) workers: Vec<AdminWorkerRow>,
    pub(super) new_code: String,
    pub(super) new_code_url: String,
    /// 给用户重置后的临时密码，只在本次响应里显示一次；普通改密为空。
    pub(super) new_password: String,
    pub(super) error: String,
}

#[derive(Template)]
#[template(path = "notice.html")]
pub(super) struct NoticeView {
    pub(super) message: String,
    pub(super) back: String,
}
