//! 邮箱验证码注册的共享逻辑：网页表单（`web_register`）与桌面端 JSON 接口
//! （`web::app_api`）都走这里，发码、限流、校验、建号只有一份实现。
//!
//! 防滥用：
//! - 同一邮箱 15 分钟内最多发 5 次；
//! - 同一 IP 15 分钟内最多发 10 次（网页与桌面端共用，防脚本换邮箱刷）；
//! - 全站 24 小时最多发 90 封（Resend 免费计划 100 封/天，留出余量）；
//! - 验证码只存哈希，10 分钟有效，错 5 次作废；
//! - 邮箱已注册时不发信，但对外提示一样，不泄露「这个邮箱有没有账号」。

use std::net::IpAddr;

use chrono::Utc;
use rand::Rng;

use crate::auth;
use crate::state::AppState;

/// 按 IP 的发码阈值：比按邮箱宽松（公司 NAT、运营商 CGNAT），
/// 拦的是「同一出口换着邮箱刷验证码」。
pub const IP_CODE_LIMIT: u32 = 10;

/// 全站发码上限：24 小时滑动窗口内最多 90 封，留在 Resend 免费计划的
/// 100 封/天以内，避免额度打满后所有人的验证码都发不出去。
pub const SITE_CODE_LIMIT: i64 = 90;

/// 全站发码配额窗口（秒）。
const SITE_CODE_WINDOW_SECS: i64 = 24 * 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeError {
    Closed,
    InvalidEmail,
    TooFrequentEmail,
    TooFrequentIp,
    DailyLimit,
    SendFailed,
    Internal,
}

impl CodeError {
    pub fn message(&self) -> String {
        match self {
            Self::Closed => "现在没有开放注册".into(),
            Self::InvalidEmail => "邮箱格式不对".into(),
            Self::TooFrequentEmail => "验证码发得太频繁，请 15 分钟后再试".into(),
            Self::TooFrequentIp => "发送太频繁，请稍后再试".into(),
            Self::DailyLimit => "验证码发送太频繁，请稍后再试".into(),
            Self::SendFailed => "验证码没能发出去，请稍后再试或联系管理员".into(),
            Self::Internal => "注册服务暂不可用，请稍后再试".into(),
        }
    }

    pub fn status(&self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::Closed => StatusCode::FORBIDDEN,
            Self::InvalidEmail => StatusCode::BAD_REQUEST,
            Self::TooFrequentEmail | Self::TooFrequentIp | Self::DailyLimit => {
                StatusCode::TOO_MANY_REQUESTS
            }
            Self::SendFailed | Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    Closed,
    Terms,
    InvalidEmail,
    InvalidPassword(String),
    ConfirmEmpty,
    PasswordMismatch,
    NoCode,
    CodeExpired,
    CodeWrong(i64),
    EmailTaken,
    Internal,
}

impl RegisterError {
    pub fn message(&self) -> String {
        match self {
            Self::Closed => "现在没有开放注册".into(),
            Self::Terms => "请先阅读并同意服务条款与隐私说明".into(),
            Self::InvalidEmail => "邮箱格式不对".into(),
            Self::InvalidPassword(msg) => msg.clone(),
            Self::ConfirmEmpty => "请再输入一次密码".into(),
            Self::PasswordMismatch => "两次输入的密码不一致".into(),
            Self::NoCode => "请先获取邮箱验证码".into(),
            Self::CodeExpired => "验证码已过期，请重新获取".into(),
            Self::CodeWrong(left) if *left <= 0 => "验证码错误次数太多，已作废，请重新获取".into(),
            Self::CodeWrong(left) => format!("验证码不对（还可以再试 {left} 次）"),
            Self::EmailTaken => "这个邮箱已经注册过了".into(),
            Self::Internal => "注册服务暂不可用，请稍后再试".into(),
        }
    }

    pub fn status(&self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::Closed => StatusCode::FORBIDDEN,
            Self::EmailTaken => StatusCode::CONFLICT,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST,
        }
    }
}

pub async fn is_open(state: &AppState) -> bool {
    crate::settings::registration_mode(&state.pool, &state.config.registration_default)
        .await
        .is_ok_and(|m| m == "open")
}

/// 发一封注册验证码。`Ok(())` 表示「对外一律提示已发出」—— 邮箱已注册时
/// 不真的发信，但返回同样的成功，不泄露账号是否存在。
pub async fn send_code(
    state: &AppState,
    ip: Option<IpAddr>,
    raw_email: &str,
) -> Result<(), CodeError> {
    if !is_open(state).await {
        return Err(CodeError::Closed);
    }
    let email = auth::normalize_email(raw_email);
    if !auth::valid_email(&email) {
        return Err(CodeError::InvalidEmail);
    }
    let ip_key = ip.map(|ip| format!("code-ip:{ip}"));
    if let Some(key) = ip_key.as_deref()
        && !state.login_failures.allowed_with(key, IP_CODE_LIMIT)
    {
        return Err(CodeError::TooFrequentIp);
    }
    let email_key = format!("code:{email}");
    if !state.login_failures.allowed(&email_key) {
        return Err(CodeError::TooFrequentEmail);
    }
    let now = Utc::now().timestamp();
    let mut tx = state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|e| {
            tracing::error!("注册发码开启事务失败: {e:#}");
            CodeError::Internal
        })?;
    sqlx::query("DELETE FROM registration_mail_sends WHERE reserved_at <= ?")
        .bind(now - SITE_CODE_WINDOW_SECS)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("清理注册发码配额失败: {e:#}");
            CodeError::Internal
        })?;
    let (sent_day,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM registration_mail_sends")
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("读取注册发码配额失败: {e:#}");
            CodeError::Internal
        })?;
    if sent_day >= SITE_CODE_LIMIT {
        let _ = tx.rollback().await;
        tracing::warn!("注册验证码 24 小时发送量达到上限");
        return Err(CodeError::DailyLimit);
    }
    let taken: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM tenants WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("查询注册邮箱失败: {e:#}");
            CodeError::Internal
        })?;
    if taken.is_none() {
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000u32));
        let quota_id: (i64,) = sqlx::query_as(
            "INSERT INTO registration_mail_sends(reserved_at) VALUES(?) RETURNING id",
        )
        .bind(now)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("预留注册发码配额失败: {e:#}");
            CodeError::Internal
        })?;
        sqlx::query(
            "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
             VALUES (?, ?, ?, ?, 0) \
             ON CONFLICT(email) DO UPDATE SET code_hash = excluded.code_hash, \
               expires_at = excluded.expires_at, created_at = excluded.created_at, attempts = 0",
        )
        .bind(&email)
        .bind(auth::token_hash(&code))
        .bind(now + 600)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("写入注册验证码失败: {e:#}");
            CodeError::Internal
        })?;
        tx.commit().await.map_err(|e| {
            tracing::error!("提交注册验证码事务失败: {e:#}");
            CodeError::Internal
        })?;
        let body = format!(
            "你的注册验证码是 {code}，10 分钟内有效。\n\n如果不是你本人操作，忽略这封邮件即可。"
        );
        match crate::notify::send_system_mail(&state.config, &email, "TimerBox 注册验证码", &body)
            .await
        {
            Ok(()) => {
                state.login_failures.note_failure(&email_key);
                if let Some(key) = ip_key.as_deref() {
                    state.login_failures.note_failure(key);
                }
            }
            Err(e) => {
                sqlx::query("DELETE FROM registration_mail_sends WHERE id = ?")
                    .bind(quota_id.0)
                    .execute(&state.pool)
                    .await
                    .ok();
                // 信没发出去，这枚验证码不能留着顶用（用户根本收不到）
                sqlx::query("DELETE FROM email_codes WHERE email = ? AND code_hash = ?")
                    .bind(&email)
                    .bind(auth::token_hash(&code))
                    .execute(&state.pool)
                    .await
                    .ok();
                tracing::error!("注册验证码发送失败: {e:#}");
                return Err(CodeError::SendFailed);
            }
        }
    } else {
        let _ = tx.rollback().await;
    }
    Ok(())
}

/// 校验验证码与密码，创建 free 套餐租户并记审计。验证码用掉即删。
pub async fn register_account(
    state: &AppState,
    raw_email: &str,
    code: &str,
    password: &str,
    password_confirm: &str,
    terms_accepted: bool,
) -> Result<crate::models::TenantId, RegisterError> {
    if !is_open(state).await {
        return Err(RegisterError::Closed);
    }
    if !terms_accepted {
        return Err(RegisterError::Terms);
    }
    let email = auth::normalize_email(raw_email);
    if !auth::valid_email(&email) {
        return Err(RegisterError::InvalidEmail);
    }
    if let Err(e) = auth::valid_password(password) {
        return Err(RegisterError::InvalidPassword(e.to_string()));
    }
    // 确认密码只用来防手滑：不回显、不落库、不进审计。
    if password_confirm.is_empty() {
        return Err(RegisterError::ConfirmEmpty);
    }
    if password != password_confirm {
        return Err(RegisterError::PasswordMismatch);
    }
    let now = Utc::now().timestamp();
    let row: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT code_hash, expires_at, attempts FROM email_codes WHERE email = ?")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("读取注册验证码失败: {e:#}");
                RegisterError::Internal
            })?;
    let Some((hash, expires_at, attempts)) = row else {
        return Err(RegisterError::NoCode);
    };
    if expires_at < now {
        sqlx::query("DELETE FROM email_codes WHERE email = ?")
            .bind(&email)
            .execute(&state.pool)
            .await
            .ok();
        return Err(RegisterError::CodeExpired);
    }
    if hash != auth::token_hash(code.trim()) {
        sqlx::query("DELETE FROM email_codes WHERE email = ? AND attempts >= 4")
            .bind(&email)
            .execute(&state.pool)
            .await
            .ok();
        sqlx::query("UPDATE email_codes SET attempts = attempts + 1 WHERE email = ?")
            .bind(&email)
            .execute(&state.pool)
            .await
            .ok();
        return Err(RegisterError::CodeWrong(4i64 - attempts));
    }
    let tenant =
        match auth::create_tenant_with_plan(&state.pool, &email, password, false, "free").await {
            Ok(t) => t,
            Err(e) if e.to_string().contains("已经注册") => {
                return Err(RegisterError::EmailTaken);
            }
            Err(e) => {
                tracing::error!("创建注册租户失败: {e:#}");
                return Err(RegisterError::Internal);
            }
        };
    sqlx::query("DELETE FROM email_codes WHERE email = ?")
        .bind(&email)
        .execute(&state.pool)
        .await
        .ok();
    state.login_failures.clear(&format!("code:{email}"));
    if let Err(e) = crate::audit::record(
        &state.pool,
        Some(tenant),
        &email,
        "tenant.register",
        "邮箱验证后自助注册（free 套餐）",
    )
    .await
    {
        tracing::warn!("注册审计记录失败: {e:#}");
    }
    tracing::info!("自助注册成功: {email}");
    Ok(tenant)
}
