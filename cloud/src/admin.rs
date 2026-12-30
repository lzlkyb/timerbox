//! 管理端共享逻辑：网页控制台与桌面 App 的 JSON API 共用。
//!
//! 这里只做管理动作本身与校验，不绑定 HTTP 形态；网页表单和 JSON 接口各自
//! 负责把结果渲染成 HTML 或 JSON。管理员看不到任何凭据明文。

use serde::Serialize;
use sqlx::SqlitePool;

use crate::audit;
use crate::models::{TenantId, TenantSummary};
use crate::state::AppState;

pub mod reports;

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
    /// 聚合统计不包含任何凭据字段；新增字段默认值保证旧桌面客户端/服务端可兼容。
    #[serde(default)]
    pub stats: AdminStats,
    #[serde(default)]
    pub trends: Vec<AdminDay>,
    #[serde(default)]
    pub workers: Vec<crate::workers::WorkerSnapshot>,
    /// Zepp 出站出口只读状态：每个出口绑了多少账号、是否正在限流冷却。
    #[serde(default)]
    pub zepp_egresses: Vec<AdminZeppEgress>,
    /// 会员功能开关（`settings.membership_enabled`）：关闭时 Free 沿用旧额度
    #[serde(default)]
    pub membership_enabled: bool,
    /// 每日执行额度的租户统一计量时区（`settings.usage_timezone`，默认 Asia/Shanghai）
    #[serde(default)]
    pub usage_timezone: String,
    /// 商业概览（方案 §10）：只读聚合，旧客户端忽略未知字段
    #[serde(default)]
    pub business: crate::membership_report::BusinessStats,
    /// 首发赠送批次进度
    #[serde(default)]
    pub launch_gift: crate::membership_gifts::LaunchGiftStatus,
}

/// 一个 Zepp 出口的只读状态。只含出口 id、类型、脱敏地址与统计，不含任何代理凭据。
#[derive(Debug, Clone, Serialize)]
pub struct AdminZeppEgress {
    pub id: String,
    /// direct / socks5 / http
    pub kind: String,
    /// 脱敏目标（如 socks5h://host:port）
    pub summary: String,
    /// 绑定到该出口的账号数
    pub bound_accounts: i64,
    /// 该出口还在冷却时剩余秒数；0 表示正常
    pub cooldown_seconds: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AdminStats {
    pub tenants: i64,
    pub active_tenants: i64,
    pub new_tenants_7d: i64,
    pub devices: i64,
    pub active_devices_24h: i64,
    pub installs: Option<crate::install_activity::InstallSummary>,
    pub cloud_tasks: i64,
    pub runs_today: i64,
    pub runs_7d: i64,
    pub successful_runs_7d: i64,
    pub failed_runs_7d: i64,
    pub attention_runs_7d: i64,
    pub due_jobs: i64,
    pub oldest_due_seconds: i64,
    pub failed_notifications: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminDay {
    pub day: String,
    pub tenants: i64,
    pub runs: i64,
    pub successful_runs: i64,
    pub failed_runs: i64,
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
    let mut rows = crate::repo::admin_list_tenants(pool).await?;
    // 有效档位与到期时间：与 membership::effective_tier 同口径，一次聚合不逐条查
    let now = chrono::Utc::now().timestamp();
    let tiers = crate::membership_report::tenant_tiers(pool, now).await?;
    let suspended: std::collections::HashSet<i64> = sqlx::query_scalar(
        "SELECT DISTINCT tenant_id FROM subscriptions \
         WHERE status = 'suspended' AND suspended_by_admin = 1 AND ends_at > ? \
             AND tier IN ('starter','plus','pro','max')",
    )
    .bind(now)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    for row in &mut rows {
        if let Some((tier, end)) = tiers.get(&row.id) {
            row.tier = Some(tier.as_str().to_string());
            row.current_period_end = *end;
        }
        row.suspended = suspended.contains(&row.id);
    }
    Ok(rows)
}

/// 有配额记录的站点 + 今天实际被访问过的站点，取并集。
pub async fn sites(pool: &SqlitePool) -> anyhow::Result<Vec<AdminSite>> {
    let day_start = crate::bjtime::day_start_ts(crate::bjtime::today());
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
    let mut stats = stats(&state.pool).await?;
    stats.installs = crate::install_activity::summary(&state.pool, state.install_counts)
        .await
        .ok();
    let trends = trends(&state.pool).await?;
    let now = chrono::Utc::now().timestamp();
    let business = crate::membership_report::business_stats(&state.pool, now).await?;
    let launch_gift = crate::membership_gifts::launch_status(&state.pool).await?;
    let membership_enabled = crate::membership::enabled(&state.pool)
        .await
        .unwrap_or(false);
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
        stats,
        trends,
        workers: state.workers.snapshot(),
        zepp_egresses: zepp_egresses(state).await?,
        membership_enabled,
        usage_timezone: crate::usage::timezone(&state.pool)
            .await
            .unwrap_or_else(|_| crate::usage::DEFAULT_TIMEZONE.to_string()),
        business,
        launch_gift,
    })
}

async fn zepp_egresses(state: &AppState) -> anyhow::Result<Vec<AdminZeppEgress>> {
    let counts = crate::zepp::ZeppEgressConfig::binding_counts(&state.pool).await?;
    let now = chrono::Utc::now().timestamp();
    Ok(state
        .config
        .zepp_egresses
        .entries()
        .iter()
        .map(|e| AdminZeppEgress {
            id: e.id().to_string(),
            kind: e.kind().to_string(),
            summary: e.summary().to_string(),
            bound_accounts: counts.get(e.id()).copied().unwrap_or(0),
            cooldown_seconds: state
                .config
                .zepp_cooldown
                .remaining(e.id(), now)
                .unwrap_or(0),
        })
        .collect())
}

async fn stats(pool: &SqlitePool) -> anyhow::Result<AdminStats> {
    let now = chrono::Utc::now().timestamp();
    // 「今日」按北京时间日切，与看板、配额业务日同一口径。
    let day_start = crate::bjtime::day_start_ts(crate::bjtime::today());
    let row = sqlx::query_as::<_, (i64,i64,i64,i64,i64,i64,i64,i64,i64,i64,i64,i64,i64,i64)>(
        "SELECT
          (SELECT COUNT(*) FROM tenants),
          (SELECT COUNT(*) FROM tenants WHERE status='active'),
          (SELECT COUNT(*) FROM tenants WHERE created_at >= ?),
          (SELECT COUNT(*) FROM devices),
          (SELECT COUNT(*) FROM devices WHERE last_seen_at >= ?),
          (SELECT COUNT(*) FROM tasks WHERE executor='cloud' AND enabled=1),
          (SELECT COUNT(*) FROM runs WHERE created_at >= ?),
          (SELECT COUNT(*) FROM runs WHERE created_at >= ?),
          (SELECT COUNT(*) FROM runs WHERE created_at >= ? AND outcome IN ('checked-in','already-checked-in')) ,
          (SELECT COUNT(*) FROM runs WHERE created_at >= ? AND outcome='failed'),
          (SELECT COUNT(*) FROM runs WHERE created_at >= ? AND outcome IN ('needs-auth','uncertain')),
          (SELECT COUNT(*) FROM cloud_jobs WHERE status='queued' AND run_at <= ?),
          (SELECT COALESCE(MAX(0, ? - MIN(run_at)), 0) FROM cloud_jobs WHERE status='queued' AND run_at <= ?),
          (SELECT COUNT(*) FROM notifications WHERE status='failed')"
    )
    .bind(now - 7 * 86_400).bind(now - 86_400).bind(day_start)
    .bind(now - 7 * 86_400).bind(now - 7 * 86_400).bind(now - 7 * 86_400)
    .bind(now - 7 * 86_400).bind(now).bind(now).bind(now)
    .fetch_one(pool).await?;
    Ok(AdminStats {
        tenants: row.0,
        active_tenants: row.1,
        new_tenants_7d: row.2,
        devices: row.3,
        active_devices_24h: row.4,
        installs: None,
        cloud_tasks: row.5,
        runs_today: row.6,
        runs_7d: row.7,
        successful_runs_7d: row.8,
        failed_runs_7d: row.9,
        attention_runs_7d: row.10,
        due_jobs: row.11,
        oldest_due_seconds: row.12,
        failed_notifications: row.13,
    })
}

async fn trends(pool: &SqlitePool) -> anyhow::Result<Vec<AdminDay>> {
    let start = crate::bjtime::today() - chrono::Days::new(13);
    let from = crate::bjtime::day_start_ts(start);
    let tenant_rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT date(created_at, 'unixepoch', '+8 hours') AS day, COUNT(*) FROM tenants WHERE created_at >= ? GROUP BY day",
    ).bind(from).fetch_all(pool).await?;
    let run_rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT date(created_at, 'unixepoch', '+8 hours') AS day, COUNT(*),
          SUM(CASE WHEN outcome IN ('checked-in','already-checked-in') THEN 1 ELSE 0 END),
          SUM(CASE WHEN outcome='failed' THEN 1 ELSE 0 END)
         FROM runs WHERE created_at >= ? GROUP BY day",
    )
    .bind(from)
    .fetch_all(pool)
    .await?;
    Ok((0..14)
        .map(|offset| {
            let day = (start + chrono::Days::new(offset))
                .format("%Y-%m-%d")
                .to_string();
            let run = run_rows.iter().find(|row| row.0 == day);
            AdminDay {
                tenants: tenant_rows
                    .iter()
                    .find(|row| row.0 == day)
                    .map(|row| row.1)
                    .unwrap_or(0),
                day,
                runs: run.map(|row| row.1).unwrap_or(0),
                successful_runs: run.map(|row| row.2).unwrap_or(0),
                failed_runs: run.map(|row| row.3).unwrap_or(0),
            }
        })
        .collect())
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
        &format!("租户 {id} → {}", crate::labels::tenant_status_label(status)),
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
        &format!(
            "{site} 每日上限 {cap}，{}",
            crate::labels::site_status_label(status)
        ),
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
        &format!("注册方式 → {}", mode_label(mode)),
    )
    .await?;
    Ok(())
}

/// 会员开关（`settings.membership_enabled`）。关闭时 Free 沿用旧额度（10 任务 / 5 凭据 /
/// 30 次），打开后按新方案 Free 1/3/30（发布时随首发赠送一起打开）。写审计。
pub async fn set_membership_enabled(
    state: &AppState,
    actor: &str,
    enabled: bool,
) -> Result<(), OpError> {
    // 与首次启用体验共用写锁，防止两个管理员同时保存后出现互斥的开关状态。
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    if !enabled && crate::trial::enabled_in(&mut tx).await? {
        return Err(OpError::Invalid(
            "已启用云端体验策略，不能关闭会员校验。可单独暂停新体验。".into(),
        ));
    }
    sqlx::query("INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .bind(crate::membership::ENABLED).bind(if enabled { "1" } else { "0" })
        .execute(&mut *tx).await?;
    tx.commit().await?;
    audit::record(
        &state.pool,
        None,
        actor,
        "membership.settings",
        if enabled {
            "会员开关已开启"
        } else {
            "会员开关已关闭（Free 沿用旧额度 10 任务 / 5 凭据）"
        },
    )
    .await?;
    Ok(())
}

/// 会员每日执行额度使用的租户统一计量时区（方案 §4.2，`settings.usage_timezone`）。
/// 只校验 IANA 名；变更只影响下一个计量窗口，不重置当前窗口已用额度。
pub async fn set_usage_timezone(
    state: &AppState,
    actor: &str,
    timezone: &str,
) -> Result<String, OpError> {
    let tz = timezone.trim();
    if !crate::usage::valid_timezone(tz) {
        return Err(OpError::Invalid(
            "时区名无效，请填写 IANA 时区名（如 Asia/Shanghai）".into(),
        ));
    }
    crate::settings::set(&state.pool, crate::usage::TIMEZONE_KEY, tz).await?;
    audit::record(
        &state.pool,
        None,
        actor,
        "membership.settings",
        &format!("计量时区 → {tz}"),
    )
    .await?;
    Ok(tz.to_string())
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

// ---------- 密码管理 ----------

/// 管理员给普通用户改密或重置密码。
///
/// - `mode = "set"`：用管理员填写的密码，明文不回显；
/// - `mode = "reset"`：生成随机临时密码，只在本次响应里回显一次。
///
/// 管理员账号受保护，自己的密码走 [`change_own_password`]。改密后吊销该租户
/// 的所有网页会话；设备令牌是独立凭据，不受影响（需要吊销请到设备页操作）。
/// 审计只记动作和租户 id，绝不记密码。
pub async fn set_user_password(
    state: &AppState,
    actor: &str,
    id: i64,
    mode: &str,
    password: &str,
) -> Result<Option<String>, OpError> {
    if !matches!(mode, "set" | "reset") {
        return Err(OpError::Invalid("改密方式不对".into()));
    }
    let target: Option<(bool,)> = sqlx::query_as("SELECT is_admin FROM tenants WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    let Some((is_admin,)) = target else {
        return Err(OpError::NotFound("没有这个用户"));
    };
    if is_admin {
        return Err(OpError::Forbidden("管理员密码请在账号安全里修改"));
    }

    // reset 模式不用管理员输入：随机生成一个，服务端只存 hash。
    let plain = if mode == "reset" {
        crate::auth::random_token(9)
    } else {
        password.to_string()
    };
    crate::auth::valid_password(&plain).map_err(|e| OpError::Invalid(e.to_string()))?;
    let hash = crate::auth::hash_password(&plain).await?;
    sqlx::query("UPDATE tenants SET password_hash = ? WHERE id = ?")
        .bind(&hash)
        .bind(id)
        .execute(&state.pool)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE tenant_id = ?")
        .bind(id)
        .execute(&state.pool)
        .await?;
    audit::record(
        &state.pool,
        Some(TenantId(id)),
        actor,
        if mode == "reset" {
            "tenant.password.reset"
        } else {
            "tenant.password.set"
        },
        &format!("租户 {id} 密码已重置，旧会话已失效"),
    )
    .await?;
    Ok((mode == "reset").then_some(plain))
}

/// 管理员改自己的密码：必须验旧密码。改完吊销全部网页会话（含当前这次），
/// 前端收到成功后要清 Cookie 并跳登录页。
pub async fn change_own_password(
    state: &AppState,
    tenant: TenantId,
    actor: &str,
    old_password: &str,
    new_password: &str,
) -> Result<(), OpError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT password_hash FROM tenants WHERE id = ?")
        .bind(tenant.0)
        .fetch_optional(&state.pool)
        .await?;
    let Some((hash,)) = row else {
        return Err(OpError::NotFound("账号不存在"));
    };
    if !crate::auth::verify_password(&hash, old_password).await {
        return Err(OpError::Invalid("当前密码不正确".to_string()));
    }
    crate::auth::valid_password(new_password).map_err(|e| OpError::Invalid(e.to_string()))?;
    let new_hash = crate::auth::hash_password(new_password).await?;
    sqlx::query("UPDATE tenants SET password_hash = ? WHERE id = ?")
        .bind(&new_hash)
        .bind(tenant.0)
        .execute(&state.pool)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE tenant_id = ?")
        .bind(tenant.0)
        .execute(&state.pool)
        .await?;
    audit::record(
        &state.pool,
        Some(tenant),
        actor,
        "admin.password.change",
        "管理员修改了自己的密码，所有会话已失效",
    )
    .await?;
    Ok(())
}

/// 生成管理员恢复码：只回显一次，库里存 hash；重新生成即让旧码作废。
/// 线上没有配置发信邮箱，忘记密码走这个码，不发邮件链接。
pub async fn generate_recovery_code(
    state: &AppState,
    tenant: TenantId,
    actor: &str,
) -> Result<String, OpError> {
    let is_admin: Option<(bool,)> = sqlx::query_as("SELECT is_admin FROM tenants WHERE id = ?")
        .bind(tenant.0)
        .fetch_optional(&state.pool)
        .await?;
    if !is_admin.is_some_and(|(v,)| v) {
        return Err(OpError::Forbidden("只有管理员能生成恢复码"));
    }
    let code = crate::auth::random_token(16);
    crate::settings::set(
        &state.pool,
        crate::settings::ADMIN_RECOVERY_HASH,
        &crate::auth::token_hash(&code),
    )
    .await?;
    audit::record(
        &state.pool,
        Some(tenant),
        actor,
        "admin.recovery.generate",
        "生成了新的管理员恢复码，旧码已作废",
    )
    .await?;
    Ok(code)
}

/// 忘记密码：管理员邮箱 + 恢复码 + 新密码。用掉即清除恢复码并吊销会话。
/// 邮箱和恢复码错了都回同一句话，不透露账号是否存在。
pub async fn reset_admin_password(
    state: &AppState,
    email: &str,
    code: &str,
    new_password: &str,
) -> Result<(), OpError> {
    let email = crate::auth::normalize_email(email);
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM tenants WHERE email = ? AND is_admin = 1 AND status = 'active'",
    )
    .bind(&email)
    .fetch_optional(&state.pool)
    .await?;
    let Some((id,)) = row else {
        return Err(OpError::Invalid("邮箱或恢复码不正确".to_string()));
    };
    let stored = crate::settings::get(&state.pool, crate::settings::ADMIN_RECOVERY_HASH).await?;
    // 恢复码是 128 位随机值，普通比较没有实际时序风险；两边都做 hash 再比，
    // 数据库被读走也拿不到可用的码。
    if stored.is_none_or(|h| h != crate::auth::token_hash(code)) {
        return Err(OpError::Invalid("邮箱或恢复码不正确".to_string()));
    }
    crate::auth::valid_password(new_password).map_err(|e| OpError::Invalid(e.to_string()))?;
    let hash = crate::auth::hash_password(new_password).await?;
    sqlx::query("UPDATE tenants SET password_hash = ? WHERE id = ?")
        .bind(&hash)
        .bind(id)
        .execute(&state.pool)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE tenant_id = ?")
        .bind(id)
        .execute(&state.pool)
        .await?;
    crate::settings::set(&state.pool, crate::settings::ADMIN_RECOVERY_HASH, "").await?;
    audit::record(
        &state.pool,
        Some(TenantId(id)),
        &email,
        "admin.password.reset",
        "管理员通过恢复码重置了密码，旧会话已失效",
    )
    .await?;
    Ok(())
}
