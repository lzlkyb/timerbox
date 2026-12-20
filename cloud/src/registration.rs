//! 邮箱验证码的共享逻辑：注册与找回密码都走这里，网页表单（`web_register`）
//! 与桌面端 JSON 接口（`web::app_api`）的发码、限流、校验、改密只有一份实现。
//!
//! 防滥用：
//! - 同一邮箱 15 分钟内最多发 5 次；
//! - 同一 IP 15 分钟内最多发 10 次（网页与桌面端共用，防脚本换邮箱刷）；
//! - 全站 24 小时最多发 90 封（Resend 免费计划 100 封/天，留出余量）；注册与
//!   找回密码共用这份配额，避免找回通道绕过全站上限；
//! - 验证码只存哈希，10 分钟有效，错 5 次作废；
//! - 注册码只给未注册邮箱发、找回码只给已注册邮箱发，不发信时对外提示一样，
//!   不泄露「这个邮箱有没有账号」。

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

/// 验证码用途：注册码只给未注册邮箱发，找回码只给已注册邮箱发。
/// 两套流程共用一个 `email_codes` 表（同一邮箱同一时刻只会落在其中一种状态）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodePurpose {
    Register,
    ResetPassword,
}

/// 发一封注册验证码。`Ok(())` 表示「对外一律提示已发出」—— 邮箱已注册时
/// 不真的发信，但返回同样的成功，不泄露账号是否存在。
pub async fn send_code(
    state: &AppState,
    ip: Option<IpAddr>,
    raw_email: &str,
) -> Result<(), CodeError> {
    send_code_for(state, ip, raw_email, CodePurpose::Register).await
}

/// 发一封找回密码验证码。未注册或已停用的邮箱不发信，但返回同样的成功，
/// 不泄露账号是否存在。
pub async fn send_reset_code(
    state: &AppState,
    ip: Option<IpAddr>,
    raw_email: &str,
) -> Result<(), CodeError> {
    send_code_for(state, ip, raw_email, CodePurpose::ResetPassword).await
}

async fn send_code_for(
    state: &AppState,
    ip: Option<IpAddr>,
    raw_email: &str,
    purpose: CodePurpose,
) -> Result<(), CodeError> {
    // 关闭注册只拦「注册新账号」；已注册用户找回密码不受注册开关影响。
    if purpose == CodePurpose::Register && !is_open(state).await {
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
    // 注册看「邮箱是否被任何账号占用」（含已封禁：邮箱唯一，发码也建不了号）；
    // 找回密码只能给状态正常的账号发，已封禁的不给发也不会收到。
    let taken: Option<(String,)> = sqlx::query_as("SELECT status FROM tenants WHERE email = ?")
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("查询注册邮箱失败: {e:#}");
            CodeError::Internal
        })?;
    let eligible = match purpose {
        CodePurpose::Register => taken.is_none(),
        CodePurpose::ResetPassword => taken.is_some_and(|(status,)| status == "active"),
    };
    if eligible {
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
        let (subject, body) = match purpose {
            CodePurpose::Register => (
                "TimerBox 注册验证码",
                format!(
                    "你的注册验证码是 {code}，10 分钟内有效。\n\n如果不是你本人操作，忽略这封邮件即可。"
                ),
            ),
            CodePurpose::ResetPassword => (
                "TimerBox 重置密码验证码",
                format!(
                    "你的重置密码验证码是 {code}，10 分钟内有效。\n\n如果不是你本人操作，请忽略这封邮件，你的密码不会被修改。"
                ),
            ),
        };
        match crate::notify::send_system_mail(&state.config, &email, subject, &body).await {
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
                tracing::error!("验证码发送失败: {e:#}");
                return Err(CodeError::SendFailed);
            }
        }
    } else {
        let _ = tx.rollback().await;
    }
    Ok(())
}

/// 校验邮箱验证码（10 分钟有效，错 5 次作废）。通过后不删码——调用方在
/// 真正用掉它（建号或改密）之后自行删除。
async fn check_code(state: &AppState, email: &str, code: &str) -> Result<(), RegisterError> {
    let now = Utc::now().timestamp();
    let row: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT code_hash, expires_at, attempts FROM email_codes WHERE email = ?")
            .bind(email)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("读取邮箱验证码失败: {e:#}");
                RegisterError::Internal
            })?;
    let Some((hash, expires_at, attempts)) = row else {
        return Err(RegisterError::NoCode);
    };
    if expires_at < now {
        sqlx::query("DELETE FROM email_codes WHERE email = ?")
            .bind(email)
            .execute(&state.pool)
            .await
            .ok();
        return Err(RegisterError::CodeExpired);
    }
    if hash != auth::token_hash(code.trim()) {
        sqlx::query("DELETE FROM email_codes WHERE email = ? AND attempts >= 4")
            .bind(email)
            .execute(&state.pool)
            .await
            .ok();
        sqlx::query("UPDATE email_codes SET attempts = attempts + 1 WHERE email = ?")
            .bind(email)
            .execute(&state.pool)
            .await
            .ok();
        return Err(RegisterError::CodeWrong(4i64 - attempts));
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
    register_account_with(
        state,
        raw_email,
        code,
        password,
        password_confirm,
        terms_accepted,
        None,
        None,
    )
    .await
}

/// 带推荐码（与注册来源 IP）的注册（方案 §3.11 / §8）：
/// 推荐码可选，无效或不符合条件时照常建号、只是不建立推荐关系，绝不阻止普通注册。
#[allow(clippy::too_many_arguments)]
pub async fn register_account_with(
    state: &AppState,
    raw_email: &str,
    code: &str,
    password: &str,
    password_confirm: &str,
    terms_accepted: bool,
    referral_code: Option<&str>,
    signup_ip: Option<&str>,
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
    // 确认密码只用来防手滑：不回显、不落库、不进审计。桌面端不传（空串跳过），
    // 网页表单传了就必须一致。
    if !password_confirm.is_empty() && password != password_confirm {
        return Err(RegisterError::PasswordMismatch);
    }
    check_code(state, &email, code).await?;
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
        "邮箱验证后自助注册（免费套餐）",
    )
    .await
    {
        tracing::warn!("注册审计记录失败: {e:#}");
    }
    let now = Utc::now().timestamp();
    // 新用户注册福利：会员开关打开时自动赠 1 个月 Starter（幂等；失败只记日志，不影响注册结果）。
    if let Err(e) = crate::membership_gifts::grant_register_gift(&state.pool, tenant, now).await {
        tracing::warn!("注册赠送失败 {email}: {e:#}");
    }
    // 老用户推荐关系（方案 §3.11）：推荐码可选，失败只记日志、不影响注册结果。
    if let Some(ref_code) = referral_code.map(str::trim).filter(|c| !c.is_empty()) {
        match crate::membership_referral::bind_on_register(
            &state.pool,
            tenant,
            ref_code,
            signup_ip,
            now,
        )
        .await
        {
            Ok(true) => tracing::info!("推荐关系已绑定: invitee={email}"),
            Ok(false) => tracing::info!("注册携带的推荐码未建立关系（无效或不符合条件）: {email}"),
            Err(e) => tracing::warn!("绑定推荐关系失败 {email}: {e:#}"),
        }
    }
    tracing::info!("自助注册成功: {email}");
    Ok(tenant)
}

/// 用邮箱验证码重置密码：只对已注册且状态正常的账号生效，改密后吊销该账号
/// 的全部会话（调用方再为本次操作建新会话，实现「重置后自动登录」）。
pub async fn reset_password(
    state: &AppState,
    raw_email: &str,
    code: &str,
    new_password: &str,
) -> Result<crate::models::TenantId, RegisterError> {
    let email = auth::normalize_email(raw_email);
    if !auth::valid_email(&email) {
        return Err(RegisterError::InvalidEmail);
    }
    if let Err(e) = auth::valid_password(new_password) {
        return Err(RegisterError::InvalidPassword(e.to_string()));
    }
    let target: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM tenants WHERE email = ? AND status = 'active'")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("查询找回密码账号失败: {e:#}");
                RegisterError::Internal
            })?;
    // 未注册 / 已停用的邮箱：与「没先发码」同一个提示，不泄露账号是否存在。
    let Some((id,)) = target else {
        return Err(RegisterError::NoCode);
    };
    check_code(state, &email, code).await?;
    let hash = auth::hash_password(new_password).await.map_err(|e| {
        tracing::error!("计算新密码哈希失败: {e:#}");
        RegisterError::Internal
    })?;
    sqlx::query("UPDATE tenants SET password_hash = ? WHERE id = ?")
        .bind(&hash)
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            tracing::error!("更新找回密码失败: {e:#}");
            RegisterError::Internal
        })?;
    sqlx::query("DELETE FROM sessions WHERE tenant_id = ?")
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            tracing::error!("吊销找回密码账号旧会话失败: {e:#}");
            RegisterError::Internal
        })?;
    sqlx::query("DELETE FROM email_codes WHERE email = ?")
        .bind(&email)
        .execute(&state.pool)
        .await
        .ok();
    state.login_failures.clear(&format!("code:{email}"));
    let tenant = crate::models::TenantId(id);
    if let Err(e) = crate::audit::record(
        &state.pool,
        Some(tenant),
        &email,
        "tenant.password.reset",
        "邮箱验证后自助重置密码，旧会话已失效",
    )
    .await
    {
        tracing::warn!("找回密码审计记录失败: {e:#}");
    }
    tracing::info!("自助重置密码成功: {email}");
    Ok(tenant)
}
