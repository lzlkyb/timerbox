//! Zepp 登录令牌缓存：成功登录后把 `app_token/user_id` 加密存库，后续刷步直接复用。
//!
//! 上游按出口 IP 累计登录次数限流（单机所有租户共用一个出口，每次都完整登录会把
//! 额度很快打光）。缓存按 `(租户, 设备, 凭据主体)` 隔离；密文用租户派生密钥封装，
//! aad 绑定用途与主体，密文被挪到别的账号 / 设备上就解不开。
//!
//! 失效判定交给调用方：用缓存令牌查设备或提交失败，就 [`clear`] 后重新完整登录。
//! 凭据更新 / 撤销、设备吊销、租户注销与密钥轮换各自负责清理或重封这张表。

use super::*;
use crate::crypto::Keyring;
use crate::models::TenantId;

/// 密文的 aad：绑定用途与凭据主体，防止挪用到别的账号或别的用途上。
pub(crate) fn aad(subject: &str) -> Vec<u8> {
    format!("zepp-token:{subject}").into_bytes()
}

/// 读出一份缓存令牌。解不开（密钥换了、密文坏了）或没有都返回 `None`，
/// 调用方走完整登录后会把它覆盖。
pub(super) async fn load(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device_id: i64,
    subject: &str,
) -> Option<Tokens> {
    let row: Option<(Vec<u8>, i64)> = sqlx::query_as(
        "SELECT ciphertext, key_version FROM zepp_tokens \
         WHERE tenant_id = ? AND device_id = ? AND subject = ?",
    )
    .bind(tenant.0)
    .bind(device_id)
    .bind(subject)
    .fetch_optional(pool)
    .await
    .ok()?;
    let (sealed, version) = row?;
    let plain = keys.open_at(tenant, version, &aad(subject), &sealed).ok()?;
    serde_json::from_slice::<Tokens>(&plain).ok()
}

/// 写入（或覆盖）一份缓存令牌。
pub(super) async fn save(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device_id: i64,
    subject: &str,
    tokens: &Tokens,
) -> Result<()> {
    let payload = serde_json::to_vec(tokens).context("序列化 Zepp 登录令牌失败")?;
    let version = crate::settings::current_key_version(pool).await?;
    let sealed = keys.seal_at(tenant, version, &aad(subject), &payload)?;
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO zepp_tokens \
         (tenant_id, device_id, subject, ciphertext, key_version, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(tenant_id, device_id, subject) DO UPDATE SET \
           ciphertext = excluded.ciphertext, key_version = excluded.key_version, \
           updated_at = excluded.updated_at",
    )
    .bind(tenant.0)
    .bind(device_id)
    .bind(subject)
    .bind(sealed)
    .bind(version)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// 清掉一份缓存令牌（令牌失效、凭据更新或撤销时调用）。
pub(super) async fn clear(
    pool: &SqlitePool,
    tenant: TenantId,
    device_id: i64,
    subject: &str,
) -> Result<()> {
    sqlx::query("DELETE FROM zepp_tokens WHERE tenant_id = ? AND device_id = ? AND subject = ?")
        .bind(tenant.0)
        .bind(device_id)
        .bind(subject)
        .execute(pool)
        .await?;
    Ok(())
}
