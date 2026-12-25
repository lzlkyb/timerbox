//! 租户与业务数据的最小模型。

use serde::Serialize;

/// 租户 id。所有业务查询都要带上它，所以单独包一层，避免和别的 i64 混用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct TenantId(pub i64);

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Tenant {
    pub id: i64,
    pub email: String,
    pub is_admin: bool,
    pub status: String,
    pub created_at: i64,
}

/// 桌面端任务的云端镜像。任务按设备存：每台电脑只覆盖自己那份。
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Task {
    pub local_id: String,
    pub kind: String,
    pub name: String,
    pub executor: String,
    pub enabled: bool,
    pub schedule_json: String,
    /// UTC Unix 秒。0 表示等待规划，None 表示没有可执行的时间点。
    pub next_run_at: Option<i64>,
    pub timezone: String,
    pub template_id: Option<String>,
    pub connection_local_id: Option<String>,
    pub cloud_capable: bool,
    pub updated_at: i64,
    /// 会员到期降级后被服务端暂停（只影响云端执行，配置与凭据保留）
    #[serde(default)]
    pub paused: bool,
    /// 任务属于哪台设备（网页触发时要按设备排队）
    pub device_id: Option<i64>,
    /// 来自 tasks 与 devices 的 join，看板上区分是哪台电脑的任务
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Command {
    pub id: String,
    pub task_local_id: String,
    pub status: String,
    pub detail: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CommandRow {
    pub id: String,
    pub device_id: i64,
    pub task_local_id: String,
    pub status: String,
    pub detail: String,
    pub created_at: i64,
    pub done_at: Option<i64>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Run {
    pub id: String,
    /// 旧记录可能没有设备归属，不能只凭 task_local_id 猜测。
    pub device_id: Option<i64>,
    pub task_local_id: String,
    pub site: Option<String>,
    pub account: Option<String>,
    pub business_day: String,
    pub outcome: String,
    pub detail: String,
    pub trigger: String,
    pub elapsed_ms: i64,
    pub retry_after: Option<i64>,
    pub created_at: i64,
    /// 可选执行读数。兼容旧版仅保存 quota 或 steps 的记录。
    pub balance_json: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub last_seen_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SessionRow {
    pub tenant_id: i64,
    pub csrf: String,
    pub email: String,
    pub is_admin: bool,
}

/// 管理端列租户用的视图：不带密码哈希，也不带任何凭据。
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct TenantSummary {
    pub id: i64,
    pub email: String,
    pub is_admin: bool,
    pub status: String,
    pub created_at: i64,
    /// 注册来源（SQL 派生，不落库）：open 开放注册 / invite 邀请注册 / admin 管理员创建
    pub source: String,
    /// `tenants.plan` 原始值（兼容字段）
    #[sqlx(default)]
    pub plan: String,
    /// 有效档位（当前管理员身份与有效订阅决定），管理员列表与会员管理用
    #[sqlx(default)]
    pub tier: Option<String>,
    /// 有效订阅的到期时间（Unix 秒；没有有效订阅为 null）
    #[sqlx(default)]
    pub current_period_end: Option<i64>,
    /// 会员权益是否被管理员暂停（`subscriptions.suspended_by_admin = 1` 且未到期）
    #[sqlx(default)]
    pub suspended: bool,
}
