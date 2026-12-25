//! 认人：密码哈希、会话、邀请码、Cookie 解析。
//!
//! 会话与 CSRF 令牌都只存哈希（会话）或随机值（CSRF），数据库被读走也拿不到
//! 可用的会话。Cookie 一律 HttpOnly + SameSite=Lax，反代后加 Secure。

use anyhow::{Context, Result, bail};
use argon2::Argon2;
use argon2::password_hash::{
    PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng,
};
use chrono::{Duration, Utc};
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::OnceLock;
use tokio::sync::Semaphore;

use crate::models::{SessionRow, TenantId};

pub const SESSION_COOKIE: &str = "tb_session";
pub const CSRF_COOKIE: &str = "tb_csrf";

/// 会话有效期：30 天。个人工具，不必天天登录。
pub const SESSION_SECS: i64 = 30 * 24 * 3600;
/// 登录失败窗口与阈值：同一邮箱 15 分钟内连续失败 5 次就停一会儿。
const FAIL_WINDOW_SECS: i64 = 15 * 60;
const FAIL_LIMIT: u32 = 5;

/// 按来源 IP 的阈值比按邮箱的更宽松。
///
/// 原因：一个出口 IP 后面可能有多个正常用户（公司 NAT、手机运营商 CGNAT）。
/// 用 5 次会把无辜的人一起锁掉，所以给 20 次。它要拦的是「换着邮箱不停试」
/// 这种扫库行为——正常用户不会在 15 分钟内失败 20 次。
pub const IP_FAIL_LIMIT: u32 = 20;

pub fn normalize_email(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

pub fn valid_email(s: &str) -> bool {
    let s = s.trim();
    if s.len() < 5 || s.len() > 254 || s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((user, domain)) = s.split_once('@') else {
        return false;
    };
    !user.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
}

pub fn valid_password(s: &str) -> Result<()> {
    let n = s.chars().count();
    if n < 10 {
        bail!("密码至少 10 位");
    }
    if n > 200 {
        bail!("密码太长");
    }
    Ok(())
}

/// Argon2 一次占约 19 MiB、耗几十到两百毫秒，是 CPU 密集操作：
/// 必须放进 `spawn_blocking`，否则会占住 tokio worker 让全站请求一起卡。
/// 容器只有 1 vCPU / 256 MB，信号量把并发压在 2 个以内，超出的在队列里等。
const ARGON2_CONCURRENCY: usize = 2;
static ARGON2_SLOTS: Semaphore = Semaphore::const_new(ARGON2_CONCURRENCY);

fn hash_password_sync(pw: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("哈希密码失败: {e}"))
}

fn verify_password_sync(hash: &str, pw: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| {
        Argon2::default()
            .verify_password(pw.as_bytes(), &parsed)
            .is_ok()
    })
}

async fn in_slot<T, F>(work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let permit = ARGON2_SLOTS
        .acquire()
        .await
        .map_err(|_| anyhow::anyhow!("密码哈希队列不可用"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|e| anyhow::anyhow!("密码哈希任务异常: {e}"))
}

pub async fn hash_password(pw: &str) -> Result<String> {
    let pw = pw.to_string();
    in_slot(move || hash_password_sync(&pw)).await?
}

/// 校验密码。在阻塞线程池里跑，不占 async worker；并发受信号量限制。
pub async fn verify_password(hash: &str, pw: &str) -> bool {
    let hash = hash.to_string();
    let pw = pw.to_string();
    in_slot(move || verify_password_sync(&hash, &pw))
        .await
        .unwrap_or(false)
}

/// 不存在的邮箱也跑一次同样代价的校验，避免用响应耗时区分「邮箱没注册」。
/// 首次现算一次占位哈希，之后复用；也在阻塞线程里，不影响 worker。
fn dummy_hash_sync() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        hash_password_sync("timerbox-dummy-password-for-timing").unwrap_or_default()
    })
}

async fn verify_login(hash: Option<&str>, pw: &str) -> bool {
    let hash = hash.map(str::to_string);
    let pw = pw.to_string();
    in_slot(move || match hash.as_deref() {
        Some(h) => verify_password_sync(h, &pw),
        None => {
            let _ = verify_password_sync(dummy_hash_sync(), &pw);
            false
        }
    })
    .await
    .unwrap_or(false)
}

pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// 建租户。邮箱冲突时给出人话，不把 SQL 错误抛给界面。
pub async fn create_tenant(
    pool: &SqlitePool,
    email: &str,
    password: &str,
    is_admin: bool,
) -> Result<TenantId> {
    create_tenant_with_plan(pool, email, password, is_admin, "free").await
}

/// 建租户并指定套餐。套餐决定任务、凭据、每日云端执行的配额（见 `quota.rs`）。
pub async fn create_tenant_with_plan(
    pool: &SqlitePool,
    email: &str,
    password: &str,
    is_admin: bool,
    plan: &str,
) -> Result<TenantId> {
    let email = normalize_email(email);
    let hash = hash_password(password).await?;
    let res = sqlx::query(
        "INSERT INTO tenants (email, password_hash, is_admin, plan, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&email)
    .bind(hash)
    .bind(is_admin)
    .bind(plan)
    .bind(Utc::now().timestamp())
    .execute(pool)
    .await;
    match res {
        Ok(r) => Ok(TenantId(r.last_insert_rowid())),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => bail!("这个邮箱已经注册过了"),
        Err(e) => Err(e).context("创建租户失败"),
    }
}

/// 邮箱 + 密码登录。只返回租户 id：界面上不需要知道更多。
pub async fn login_tenant(
    pool: &SqlitePool,
    email: &str,
    password: &str,
) -> Result<Option<TenantId>> {
    let email = normalize_email(email);
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, password_hash FROM tenants WHERE email = ? AND status = 'active'",
    )
    .bind(&email)
    .fetch_optional(pool)
    .await?;
    let ok = verify_login(row.as_ref().map(|(_, hash)| hash.as_str()), password).await;
    Ok(match (ok, row) {
        (true, Some((id, _))) => Some(TenantId(id)),
        _ => None,
    })
}

/// 首次启动创建管理员；已存在则什么都不做（不会偷偷改密码）。
pub async fn ensure_admin(pool: &SqlitePool, email: &str, password: &str) -> Result<()> {
    let email = normalize_email(email);
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM tenants WHERE email = ?")
        .bind(&email)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        create_tenant(pool, &email, password, true).await?;
        tracing::info!("已创建管理员账号 {email}");
    }
    Ok(())
}

pub async fn create_session(pool: &SqlitePool, tenant: TenantId, csrf: &str) -> Result<String> {
    let token = random_token(32);
    let now = Utc::now().timestamp();
    sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, tenant_id, csrf, created_at, expires_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(token_hash(&token))
    .bind(tenant.0)
    .bind(csrf)
    .bind(now)
    .bind(now + SESSION_SECS)
    .execute(pool)
    .await?;
    Ok(token)
}

pub async fn session(pool: &SqlitePool, token: &str) -> Result<Option<SessionRow>> {
    let row: Option<SessionRow> = sqlx::query_as(
        "SELECT s.tenant_id, s.csrf, t.email, t.is_admin \
         FROM sessions s JOIN tenants t ON t.id = s.tenant_id \
         WHERE s.token_hash = ? AND s.expires_at > ? AND t.status = 'active'",
    )
    .bind(token_hash(token))
    .bind(Utc::now().timestamp())
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn delete_session(pool: &SqlitePool, token: &str) -> Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash(token))
        .execute(pool)
        .await?;
    Ok(())
}

// ---------- 邀请码 ----------

/// 去掉容易看错的 I/O/0/1，8 位，念得出来也打得对。
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;

pub fn new_invite_code() -> String {
    let mut buf = vec![0u8; CODE_LEN];
    OsRng.fill_bytes(&mut buf);
    buf.iter()
        .map(|b| CODE_ALPHABET[*b as usize % CODE_ALPHABET.len()] as char)
        .collect()
}

pub fn normalize_code(code: &str) -> String {
    code.trim().to_ascii_uppercase().replace([' ', '-'], "")
}

pub async fn create_invite(pool: &SqlitePool, created_by: TenantId, days: i64) -> Result<String> {
    let code = new_invite_code();
    let now = Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO invites (code_hash, created_by, created_at, expires_at) VALUES (?, ?, ?, ?)",
    )
    .bind(token_hash(&code))
    .bind(created_by.0)
    .bind(now)
    .bind(now + Duration::days(days).num_seconds())
    .execute(pool)
    .await?;
    Ok(code)
}

/// 用邀请码注册。整个过程在一个事务里：邀请码被用掉与租户创建同生共死，
/// 两个人同时用一个码也只会有一个成功。
pub async fn join_with_invite(
    pool: &SqlitePool,
    code: &str,
    email: &str,
    password: &str,
) -> Result<TenantId> {
    if !valid_email(email) {
        bail!("邮箱格式不对");
    }
    valid_password(password)?;
    let code = normalize_code(code);
    if code.len() != CODE_LEN {
        bail!("邀请码格式不对");
    }
    let email = normalize_email(email);
    let hash = hash_password(password).await?;
    let now = Utc::now().timestamp();

    let mut tx = pool.begin().await?;
    let row: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT expires_at, used_by FROM invites WHERE code_hash = ?")
            .bind(token_hash(&code))
            .fetch_optional(&mut *tx)
            .await?;
    let Some((expires_at, used_by)) = row else {
        bail!("邀请码无效");
    };
    if used_by.is_some() {
        bail!("邀请码已经用过了");
    }
    if expires_at < now {
        bail!("邀请码已过期，请向管理员要一个新的");
    }
    // 新加入的用户按新档位 Free 建号；旧 `invite` 值已迁移为 `legacy_invite`（历史权益）。
    let res = sqlx::query(
        "INSERT INTO tenants (email, password_hash, is_admin, plan, created_at) VALUES (?, ?, 0, 'free', ?)",
    )
    .bind(&email)
    .bind(hash)
    .bind(now)
    .execute(&mut *tx)
    .await;
    let id = match res {
        Ok(r) => r.last_insert_rowid(),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            bail!("这个邮箱已经注册过了")
        }
        Err(e) => return Err(e).context("创建租户失败"),
    };
    let updated = sqlx::query(
        "UPDATE invites SET used_by = ?, used_at = ? WHERE code_hash = ? AND used_by IS NULL",
    )
    .bind(id)
    .bind(now)
    .bind(token_hash(&code))
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        bail!("邀请码刚刚被用掉了");
    }
    tx.commit().await?;
    if let Err(e) = crate::membership_gifts::grant_register_gift(pool, TenantId(id), now).await {
        tracing::warn!("邀请码注册赠送失败 tenant={id}: {e:#}");
    }
    Ok(TenantId(id))
}

// ---------- Cookie ----------

pub fn cookie_value(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name).then(|| v.to_string())
        })
}

pub fn cookie_header(name: &str, value: &str, max_age: i64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}")
}

pub fn clear_cookie_header(name: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax{secure}")
}

/// 登录失败计数（进程内）：单实例部署够用，重启清零。
#[derive(Default)]
pub struct LoginFailures {
    inner: std::sync::Mutex<HashMap<String, FailWindow>>,
}

const MAX_TRACKED_FAILURES: usize = 16_384;

#[derive(Clone, Copy)]
struct FailWindow {
    count: u32,
    first: i64,
}

impl LoginFailures {
    pub fn allowed(&self, key: &str) -> bool {
        self.allowed_with(key, FAIL_LIMIT)
    }

    /// 用自定义阈值判断。按 IP 计数时传 [`IP_FAIL_LIMIT`]，
    /// 因为同一个出口 IP 后面可能有多个正常用户。
    pub fn allowed_with(&self, key: &str, limit: u32) -> bool {
        let now = Utc::now().timestamp();
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match m.get(key) {
            Some(w) if now - w.first < FAIL_WINDOW_SECS => w.count < limit,
            Some(_) => {
                m.remove(key);
                true
            }
            None => true,
        }
    }

    pub fn note_failure(&self, key: &str) {
        let now = Utc::now().timestamp();
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // Login keys include attacker-controlled email addresses and source IPs.
        // Bound this process-local cache so unique-key traffic cannot grow it forever.
        if !m.contains_key(key) && m.len() >= MAX_TRACKED_FAILURES {
            m.retain(|_, w| now - w.first < FAIL_WINDOW_SECS);
            if m.len() >= MAX_TRACKED_FAILURES
                && let Some(oldest) = m
                    .iter()
                    .min_by_key(|(_, window)| window.first)
                    .map(|(key, _)| key.clone())
            {
                m.remove(&oldest);
            }
        }
        let w = m.entry(key.to_string()).or_insert(FailWindow {
            count: 0,
            first: now,
        });
        if now - w.first >= FAIL_WINDOW_SECS {
            *w = FailWindow {
                count: 1,
                first: now,
            };
        } else {
            w.count += 1;
        }
    }

    pub fn clear(&self, key: &str) {
        let mut m = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        m.remove(key);
    }
}

#[cfg(test)]
mod tests;
