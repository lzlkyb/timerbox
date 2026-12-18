//! 主密钥轮换：把所有凭据与通知渠道的密文逐行重包到新版本。
//!
//! 每一行独立提交：任何一行解不开就立刻停下并报错。已经换过的行在新版本上照常可读，
//! 没换到的行仍在旧版本上，所以中途失败不会让数据变成不可用。
//!
//! 这里换的是「租户派生密钥的版本」，不是主密钥文件本身。真正更换主密钥文件需要
//! 先用旧密钥跑完一次轮换……主密钥换了就没有旧密钥了，所以那种轮换必须用
//! 「旧主密钥解包 → 新主密钥重新派生」的工具，由运维在停机窗口里做，不在这个接口里。

use anyhow::{Context, Result};
use sqlx::SqlitePool;

use crate::crypto::Keyring;
use crate::models::TenantId;
use crate::settings::{self, KEY_VERSION};

pub async fn rotate(pool: &SqlitePool, keys: &Keyring) -> Result<(usize, i64)> {
    let current = settings::current_key_version(pool).await?;
    let next = current + 1;
    let mut count = 0usize;

    let creds: Vec<(i64, i64, i64, String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT id, tenant_id, key_version, kind, subject, ciphertext FROM credentials",
    )
    .fetch_all(pool)
    .await?;
    for (id, tenant_id, version, kind, subject, sealed) in creds {
        let tenant = TenantId(tenant_id);
        let aad = format!("credential:{kind}:{subject}").into_bytes();
        let plain = keys
            .open_at(tenant, version, &aad, &sealed)
            .with_context(|| format!("凭据 {kind}/{subject} 用第 {version} 版密钥解不开"))?;
        let resealed = keys.seal_at(tenant, next, &aad, &plain)?;
        // 顺手把指纹重算成现在的算法（每租户密钥的 HMAC）：更早的行可能是无盐哈希，
        // 轮换是唯一既有明文又不用用户重传的时机，过一遍就补齐了
        let fp = keys.fingerprint(tenant, &plain)?;
        sqlx::query(
            "UPDATE credentials SET ciphertext = ?, key_version = ?, fingerprint = ? WHERE id = ?",
        )
        .bind(resealed)
        .bind(next)
        .bind(fp)
        .bind(id)
        .execute(pool)
        .await?;
        count += 1;
    }

    let tokens: Vec<(i64, i64, i64, String, Vec<u8>)> = sqlx::query_as(
        "SELECT tenant_id, device_id, key_version, subject, ciphertext FROM zepp_tokens",
    )
    .fetch_all(pool)
    .await?;
    for (tenant_id, device_id, version, subject, sealed) in tokens {
        let tenant = TenantId(tenant_id);
        let aad = crate::zepp::token_aad(&subject);
        // 登录令牌只是减少登录次数的缓存：解不开就删掉，下次刷步重新登录即可，
        // 不让一份坏缓存把整次密钥轮换卡住。
        let Ok(plain) = keys.open_at(tenant, version, &aad, &sealed) else {
            tracing::warn!("Zepp 登录令牌缓存解不开，已删除（下次刷步会重新登录）");
            sqlx::query(
                "DELETE FROM zepp_tokens WHERE tenant_id = ? AND device_id = ? AND subject = ?",
            )
            .bind(tenant.0)
            .bind(device_id)
            .bind(&subject)
            .execute(pool)
            .await?;
            continue;
        };
        let resealed = keys.seal_at(tenant, next, &aad, &plain)?;
        sqlx::query(
            "UPDATE zepp_tokens SET ciphertext = ?, key_version = ? \
             WHERE tenant_id = ? AND device_id = ? AND subject = ?",
        )
        .bind(resealed)
        .bind(next)
        .bind(tenant.0)
        .bind(device_id)
        .bind(&subject)
        .execute(pool)
        .await?;
        count += 1;
    }

    let channels: Vec<(i64, i64, i64, String, Vec<u8>)> =
        sqlx::query_as("SELECT id, tenant_id, key_version, kind, config_enc FROM channels")
            .fetch_all(pool)
            .await?;
    for (id, tenant_id, version, kind, sealed) in channels {
        let tenant = TenantId(tenant_id);
        let aad = format!("channel:{kind}").into_bytes();
        let plain = keys
            .open_at(tenant, version, &aad, &sealed)
            .with_context(|| format!("通知渠道 {kind} 用第 {version} 版密钥解不开"))?;
        let resealed = keys.seal_at(tenant, next, &aad, &plain)?;
        sqlx::query("UPDATE channels SET config_enc = ?, key_version = ? WHERE id = ?")
            .bind(resealed)
            .bind(next)
            .bind(id)
            .execute(pool)
            .await?;
        count += 1;
    }

    settings::set(pool, KEY_VERSION, &next.to_string()).await?;
    Ok((count, next))
}
