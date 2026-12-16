//! 管理端共享逻辑：网页控制台与桌面 App 的 JSON API 共用。
//!
//! 这里只做管理动作本身与校验，不绑定 HTTP 形态；网页表单和 JSON 接口各自
//! 负责把结果渲染成 HTML 或 JSON。管理员看不到任何凭据明文。

use serde::Serialize;
use sqlx::SqlitePool;

use crate::audit;
use crate::models::{TenantId, TenantSummary};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize)]
pub struct AdminSite {
    pub site: String,
    pub daily_cap: i64,
    pub status: String,
    pub used_today: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminOverview {
    pub registration: String,
    pub smtp_configured: bool,
    pub key_version: i64,
    pub tenants: Vec<TenantSummary>,
    pub sites: Vec<AdminSite>,
    pub audit: Vec<audit::AuditRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Invite {
    pub code: String,
    pub url: String,
    pub expires_in_days: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteLimit {
    pub site: String,
    pub daily_cap: i64,
    pub status: String,
}

#[derive(Debug)]
pub enum OpError {
    /// 参数不合法，消息可以直接展示给管理员。
    Invalid(String),
    NotFound(&'static str),
    Forbidden(&'static str),
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for OpError {
    fn from(e: sqlx::Error) -> Self {
        Self::Internal(e.into())
    }
}

impl From<anyhow::Error> for OpError {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(e)
    }
}

impl OpError {
    pub fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Invalid(msg) => anyhow::anyhow!(msg),
            Self::NotFound(msg) | Self::Forbidden(msg) => anyhow::anyhow!(msg),
            Self::Internal(e) => e,
        }
    }
}

pub fn mode_label(mode: &str) -> &'static str {
    match mode {
        "open" => "开放注册",
        "closed" => "关闭注册",
        _ => "邀请制",
    }
}

/// 管理端：列租户。故意不带密码哈希与任何凭据。
pub async fn tenants(pool: &SqlitePool) -> anyhow::Result<Vec<TenantSummary>> {
    crate::repo::admin_list_tenants(pool).await
}

/// 有配额记录的站点 + 今天实际被访问过的站点，取并集。
pub async fn sites(pool: &SqlitePool) -> anyhow::Result<Vec<AdminSite>> {
    let day_start = chrono::Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|d| d.and_utc().timestamp())
        .unwrap_or(0);
    let limits: Vec<(String, i64, String)> =
        sqlx::query_as("SELECT site, daily_cap, status FROM site_limits ORDER BY site")
            .fetch_all(pool)
            .await?;
    let usage: Vec<(String, i64)> = sqlx::query_as(
        "SELECT site, COUNT(*) FROM runs WHERE site IS NOT NULL AND created_at >= ? GROUP BY site",
    )
    .bind(day_start)
    .fetch_all(pool)
    .await?;
    let mut rows: Vec<AdminSite> = limits
        .into_iter()
        .map(|(site, daily_cap, status)| AdminSite {
            used_today: usage
                .iter()
                .find(|(s, _)| *s == site)
                .map(|(_, n)| *n)
                .unwrap_or(0),
            site,
            daily_cap,
            status,
        })
        .collect();
    for (site, used) in usage {
        if !rows.iter().any(|s| s.site == site) {
            rows.push(AdminSite {
                site,
                daily_cap: 200,
                status: "open".into(),
                used_today: used,
            });
        }
    }
    rows.sort_by_key(|s| std::cmp::Reverse(s.used_today));
    Ok(rows)
}

pub async fn overview(state: &AppState) -> anyhow::Result<AdminOverview> {
    Ok(AdminOverview {
        registration: crate::settings::registration_mode(
            &state.pool,
            &state.config.registration_default,
        )
        .await?,
        smtp_configured: state.config.smtp.is_some(),
        key_version: crate::settings::current_key_version(&state.pool).await?,
        tenants: tenants(&state.pool).await?,
        sites: sites(&state.pool).await?,
        audit: audit::recent(&state.pool, 60).await?,
    })
}

pub async fn create_invite(state: &AppState, created_by: TenantId) -> anyhow::Result<Invite> {
    let code = crate::auth::create_invite(&state.pool, created_by, 7).await?;
    Ok(Invite {
        url: state.config.join_url(&code),
        code,
        expires_in_days: 7,
    })
}

/// 封禁/解封租户。被封的租户立刻登录不了、会话失效、设备令牌也不认。
pub async fn set_tenant_status(
    state: &AppState,
    actor: &str,
    id: i64,
    status: &str,
) -> Result<(), OpError> {
    if !matches!(status, "active" | "disabled") {
        return Err(OpError::Invalid("状态不对".into()));
    }
    let target_admin: Option<(bool,)> = sqlx::query_as("SELECT is_admin FROM tenants WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    let Some((is_admin,)) = target_admin else {
        return Err(OpError::NotFound("没有这个租户"));
    };
    if is_admin {
        return Err(OpError::Forbidden("不能封禁管理员"));
    }
    sqlx::query("UPDATE tenants SET status = ? WHERE id = ?")
        .bind(status)
        .bind(id)
        .execute(&state.pool)
        .await?;
    // 封禁时把现有会话一并清掉
    sqlx::query("DELETE FROM sessions WHERE tenant_id = ?")
        .bind(id)
        .execute(&state.pool)
        .await?;
    audit::record(
        &state.pool,
        None,
        actor,
        "tenant.status",
        &format!("租户 {id} → {status}"),
    )
    .await?;
    Ok(())
}

pub async fn set_site_limit(
    state: &AppState,
    actor: &str,
    raw_site: &str,
    daily_cap: Option<i64>,
    status: &str,
) -> Result<SiteLimit, OpError> {
    let site = raw_site.trim().to_lowercase();
    if site.is_empty() || site.len() > 253 || !site.contains('.') {
        return Err(OpError::Invalid("站点域名不对".into()));
    }
    if !matches!(status, "open" | "paused") {
        return Err(OpError::Invalid("站点状态不对".into()));
    }
    let cap = daily_cap.unwrap_or(200).clamp(1, 100_000);
    sqlx::query(
        "INSERT INTO site_limits (site, daily_cap, status, note) VALUES (?, ?, ?, '') \
         ON CONFLICT(site) DO UPDATE SET daily_cap = excluded.daily_cap, status = excluded.status",
    )
    .bind(&site)
    .bind(cap)
    .bind(status)
    .execute(&state.pool)
    .await?;
    audit::record(
        &state.pool,
        None,
        actor,
        "site.limit",
        &format!("{site} 每日上限 {cap}，{status}"),
    )
    .await?;
    Ok(SiteLimit {
        site,
        daily_cap: cap,
        status: status.to_string(),
    })
}

pub async fn set_registration(state: &AppState, actor: &str, mode: &str) -> Result<(), OpError> {
    if !matches!(mode, "invite" | "open" | "closed") {
        return Err(OpError::Invalid("注册方式不对".into()));
    }
    if mode == "open" && state.config.smtp.is_none() {
        return Err(OpError::Invalid(
            "开放注册需要先配置系统发信邮箱（TIMERBOX_SMTP_URL 与 TIMERBOX_SMTP_FROM）".into(),
        ));
    }
    crate::settings::set(&state.pool, crate::settings::REGISTRATION, mode).await?;
    audit::record(
        &state.pool,
        None,
        actor,
        "registration.mode",
        &format!("注册方式 → {mode}"),
    )
    .await?;
    Ok(())
}

/// 密钥轮换。失败信息可以直接给管理员看，并记录一条失败审计。
pub async fn rotate_keys(state: &AppState, actor: &str) -> Result<(usize, i64), String> {
    match crate::rotation::rotate(&state.pool, &state.keys).await {
        Ok((n, version)) => {
            if let Err(e) = audit::record(
                &state.pool,
                None,
                actor,
                "keys.rotate",
                &format!("重包 {n} 条密文到第 {version} 版"),
            )
            .await
            {
                tracing::error!("记录密钥轮换审计失败: {e:#}");
            }
            Ok((n, version))
        }
        Err(e) => {
            tracing::error!("密钥轮换中止: {e:#}");
            if let Err(audit_error) = audit::record(
                &state.pool,
                None,
                actor,
                "keys.rotate.failed",
                "密钥轮换中止",
            )
            .await
            {
                tracing::error!("记录密钥轮换失败审计也失败: {audit_error:#}");
            }
            Err(format!("轮换中止（已换过的行仍然可用）：{e}"))
        }
    }
}
