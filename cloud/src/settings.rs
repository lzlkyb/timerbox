//! 全站设置（键值）：注册方式、当前密钥版本等。管理员在页面上改，落库后立刻生效。

use anyhow::Result;
use sqlx::SqlitePool;

pub const REGISTRATION: &str = "registration"; // invite | open | closed
pub const KEY_VERSION: &str = "credential_key_version";
/// 管理员恢复码的哈希（不是码本身）。生成时覆盖，用掉或重新生成即作废。
pub const ADMIN_RECOVERY_HASH: &str = "admin_recovery_hash";

pub async fn get(pool: &SqlitePool, key: &str) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(v,)| v))
}

pub async fn get_or(pool: &SqlitePool, key: &str, default: &str) -> Result<String> {
    Ok(get(pool, key).await?.unwrap_or_else(|| default.to_string()))
}

pub async fn set(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

/// 当前凭据密钥版本。没轮换过就是 1。
pub async fn current_key_version(pool: &SqlitePool) -> Result<i64> {
    let v = get_or(pool, KEY_VERSION, "1").await?;
    Ok(v.trim().parse::<i64>().unwrap_or(1).max(1))
}

/// 注册方式：库里没设过时用启动配置的默认值。
pub async fn registration_mode(pool: &SqlitePool, default: &str) -> Result<String> {
    let v = get_or(pool, REGISTRATION, default).await?;
    Ok(match v.as_str() {
        "open" | "closed" => v,
        _ => "invite".to_string(),
    })
}
