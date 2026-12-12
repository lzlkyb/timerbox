//! 云端凭据：只存密文。界面上只看得到主体、标签与指纹，明文不出现在任何响应里。
//!
//! 主体（`subject`）就是桌面端的授权引用，任务镜像用同一个值找到自己的凭据。
//! 密文的 aad 绑定「用途 + 主体」，密文被挪到别的任务或别的用途上就解不开。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;

use crate::audit;
use crate::crypto::{Keyring, fingerprint};
use crate::models::TenantId;

pub const KIND_NEWAPI: &str = "newapi-token";
pub const KIND_ZEPP: &str = "zepp-account";
/// Zepp 账号在每个租户下只有一份，主体固定
pub const ZEPP_SUBJECT: &str = "default";

const MAX_PAYLOAD: usize = 8 * 1024;

/// 一条云端任务对应哪份凭据：(凭据类型, 主体)。
/// 站点签到按授权引用找，快照里没带授权引用的退回任务标识；刷步用租户下唯一的那份账号。
/// 执行器按它取凭据，吊销设备时也按它判断一份凭据还有没有人在用。
pub fn key_for(kind: &str, connection: Option<&str>, task_local_id: &str) -> (String, String) {
    if kind == "site-checkin" {
        (
            KIND_NEWAPI.to_string(),
            connection.unwrap_or(task_local_id).to_string(),
        )
    } else {
        (KIND_ZEPP.to_string(), ZEPP_SUBJECT.to_string())
    }
}

/// 桌面端上传凭据时提交的内容。`payload` 整体加密，`label`/`origin` 是可展示的元数据。
#[derive(Debug, Deserialize, Serialize)]
pub struct CredentialInput {
    pub kind: String,
    pub subject: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub origin: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct CredentialMeta {
    pub kind: String,
    pub subject: String,
    pub label: String,
    pub origin: String,
    pub fingerprint: String,
    pub created_at: i64,
    /// 上传它的设备。设备接口上只列自己的，所以那里没填 id 与名字。
    #[serde(default)]
    pub device_id: Option<i64>,
    #[serde(default)]
    pub device: String,
}

/// 提交给执行器的已解密凭据。
pub struct Opened {
    pub origin: String,
    pub label: String,
    pub payload: Value,
}

fn aad(kind: &str, subject: &str) -> Vec<u8> {
    format!("credential:{kind}:{subject}").into_bytes()
}

/// 校验并规范化：返回 (规范化 origin, 序列化后的 payload)。
pub fn validate(input: &CredentialInput) -> Result<(String, String)> {
    if !matches!(input.kind.as_str(), KIND_NEWAPI | KIND_ZEPP) {
        bail!("不支持的凭据类型");
    }
    let subject = input.subject.trim();
    if subject.is_empty() || subject.chars().count() > 120 {
        bail!("凭据主体不合法");
    }
    if input.label.chars().count() > 80 {
        bail!("凭据标签太长");
    }
    let payload = serde_json::to_string(&input.payload).context("凭据内容无法序列化")?;
    if payload.len() > MAX_PAYLOAD {
        bail!("凭据内容太大");
    }
    let obj = input.payload.as_object().context("凭据内容必须是对象")?;
    match input.kind.as_str() {
        KIND_NEWAPI => {
            let token = obj
                .get("token")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty());
            let cookie = obj
                .get("cookie")
                .and_then(Value::as_str)
                .is_some_and(|c| !c.is_empty());
            if !token && !cookie {
                bail!("站点凭据缺少访问令牌或会话");
            }
            if !obj.get("user_id").is_some_and(Value::is_number) {
                bail!("站点凭据缺少用户 id");
            }
        }
        _ => {
            let password = obj
                .get("password")
                .and_then(Value::as_str)
                .is_some_and(|p| !p.is_empty());
            if !password {
                bail!("Zepp 凭据缺少密码");
            }
        }
    }
    let origin = normalize_origin(&input.origin)?;
    Ok((origin, payload))
}

/// 站点地址只保留 scheme + host + port，去掉路径、查询和用户信息。
pub fn normalize_origin(raw: &str) -> Result<String> {
    if raw.trim().is_empty() {
        return Ok(String::new());
    }
    let url = url::Url::parse(raw.trim()).map_err(|_| anyhow::anyhow!("站点地址不是合法 URL"))?;
    if !matches!(url.scheme(), "https" | "http") {
        bail!("站点地址必须是 http(s)");
    }
    if url.host_str().is_none() {
        bail!("站点地址缺少主机名");
    }
    Ok(url
        .origin()
        .ascii_serialization()
        .trim_end_matches('/')
        .to_string())
}

/// 凭据属于上传它的那台设备：Zepp 的主体是固定值，两台电脑各自一份账号密码，
/// 不按设备分开就会互相覆盖（用着别人的账号登录）。站点授权的引用是 UUID，
/// 跨设备本来就不重名，带上设备只是为了「同一条记录只能由它的主人改」。
pub async fn upsert(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device: i64,
    actor: &str,
    input: &CredentialInput,
) -> Result<CredentialMeta> {
    let (origin, payload) = validate(input)?;
    let subject = input.subject.trim().to_string();
    let label = input.label.trim().to_string();
    let fp = fingerprint(payload.as_bytes());
    let version = crate::settings::current_key_version(pool).await?;
    // aad 只绑用途与主体，不绑设备：密文从一行挪到另一行就解不开的本事已经由这两样保证，
    // 而把设备塞进去会让旧的密文在迁移后全部失效。
    let sealed = keys.seal_at(
        tenant,
        version,
        &aad(&input.kind, &subject),
        payload.as_bytes(),
    )?;
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO credentials (tenant_id, device_id, kind, subject, ciphertext, key_version, \
         fingerprint, label, origin, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(tenant_id, device_id, kind, subject) DO UPDATE SET \
           ciphertext = excluded.ciphertext, key_version = excluded.key_version, \
           fingerprint = excluded.fingerprint, label = excluded.label, origin = excluded.origin",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(&input.kind)
    .bind(&subject)
    .bind(sealed)
    .bind(version)
    .bind(&fp)
    .bind(&label)
    .bind(&origin)
    .bind(now)
    .execute(pool)
    .await?;
    audit::record(
        pool,
        Some(tenant),
        actor,
        "credential.upsert",
        &format!("{} {} {}", input.kind, label, origin),
    )
    .await?;
    Ok(CredentialMeta {
        kind: input.kind.clone(),
        subject,
        label,
        origin,
        fingerprint: fp,
        created_at: now,
        device_id: Some(device),
        device: String::new(),
    })
}

/// 看板用：这个账号下所有设备的凭据，带上设备名（人看得出是谁的）。
pub async fn list(pool: &SqlitePool, tenant: TenantId) -> Result<Vec<CredentialMeta>> {
    let rows = sqlx::query_as::<_, CredentialMeta>(
        "SELECT c.kind, c.subject, c.label, c.origin, c.fingerprint, c.created_at, \
                c.device_id AS device_id, COALESCE(d.name, '') AS device \
         FROM credentials c LEFT JOIN devices d ON d.id = c.device_id \
         WHERE c.tenant_id = ? AND c.device_id IS NOT NULL ORDER BY d.name, c.created_at",
    )
    .bind(tenant.0)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 设备接口用：只列自己的。另一台电脑的凭据与它无关。
pub async fn list_for_device(
    pool: &SqlitePool,
    tenant: TenantId,
    device: i64,
) -> Result<Vec<CredentialMeta>> {
    let rows = sqlx::query_as::<_, CredentialMeta>(
        "SELECT kind, subject, label, origin, fingerprint, created_at, \
                device_id AS device_id, '' AS device \
         FROM credentials WHERE tenant_id = ? AND device_id = ? ORDER BY created_at",
    )
    .bind(tenant.0)
    .bind(device)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 给执行器用：解密后返回。调用方不能把 `payload` 写进日志或运行详情。
pub async fn open(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
) -> Result<Option<Opened>> {
    let mut row = read_for_device(pool, tenant, device, kind, subject).await?;
    if row.is_none() {
        // 迁移前的旧行没有设备归属。谁先来取就归谁 —— 只有一台电脑的账号
        // 升级之后不必为了「凭据找不到」再关一次、开一次云端执行。
        let adopted = sqlx::query(
            "UPDATE credentials SET device_id = ? \
             WHERE tenant_id = ? AND device_id IS NULL AND kind = ? AND subject = ?",
        )
        .bind(device)
        .bind(tenant.0)
        .bind(kind)
        .bind(subject)
        .execute(pool)
        .await?;
        if adopted.rows_affected() > 0 {
            row = read_for_device(pool, tenant, device, kind, subject).await?;
        }
    }
    let Some((sealed, version, label, origin)) = row else {
        return Ok(None);
    };
    let plain = keys
        .open_at(tenant, version, &aad(kind, subject), &sealed)
        .map_err(|_| anyhow::anyhow!("凭据解密失败（密钥已更换或密文损坏）"))?;
    let payload = serde_json::from_slice(&plain).context("凭据内容不是合法 JSON")?;
    Ok(Some(Opened {
        origin,
        label,
        payload,
    }))
}

type SealedRow = (Vec<u8>, i64, String, String);

async fn read_for_device(
    pool: &SqlitePool,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
) -> Result<Option<SealedRow>> {
    Ok(sqlx::query_as(
        "SELECT ciphertext, key_version, label, origin FROM credentials \
         WHERE tenant_id = ? AND device_id = ? AND kind = ? AND subject = ?",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(kind)
    .bind(subject)
    .fetch_optional(pool)
    .await?)
}

/// 撤销即删除密文。任务下次执行时会因为找不到凭据而进入「需重新授权」。
///
/// `device` 为空表示网页上按租户撤销（看板里那一行来自哪个设备已经写在表单里，
/// 正常都有值；空值只用于「清掉迁移前没有归属的旧行」）。
pub async fn revoke(
    pool: &SqlitePool,
    tenant: TenantId,
    device: Option<i64>,
    actor: &str,
    kind: &str,
    subject: &str,
) -> Result<bool> {
    let done = match device {
        Some(device) => {
            sqlx::query(
                "DELETE FROM credentials \
                 WHERE tenant_id = ? AND device_id = ? AND kind = ? AND subject = ?",
            )
            .bind(tenant.0)
            .bind(device)
            .bind(kind)
            .bind(subject)
            .execute(pool)
            .await?
        }
        None => {
            // 只清迁移前没有归属的旧行。不带 device 的删除绝不能碰有归属的记录，
            // 否则会把别的设备正在用的那份一起删掉。
            sqlx::query(
                "DELETE FROM credentials \
                 WHERE tenant_id = ? AND device_id IS NULL AND kind = ? AND subject = ?",
            )
            .bind(tenant.0)
            .bind(kind)
            .bind(subject)
            .execute(pool)
            .await?
        }
    };
    let deleted = done.rows_affected() > 0;
    if deleted {
        audit::record(
            pool,
            Some(tenant),
            actor,
            "credential.revoke",
            &format!("{kind} {subject}"),
        )
        .await?;
    }
    Ok(deleted)
}

pub async fn exists(
    pool: &SqlitePool,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
) -> Result<bool> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM credentials \
         WHERE tenant_id = ? AND device_id = ? AND kind = ? AND subject = ?",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(kind)
    .bind(subject)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

pub async fn count(pool: &SqlitePool, tenant: TenantId) -> Result<i64> {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(pool)
        .await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(kind: &str, payload: Value) -> CredentialInput {
        CredentialInput {
            kind: kind.into(),
            subject: "conn-1".into(),
            label: "主账号".into(),
            origin: "https://api.example.com/console?x=1#y".into(),
            payload,
        }
    }

    #[test]
    fn origin_is_normalized() {
        let (origin, _) = validate(&input(
            KIND_NEWAPI,
            serde_json::json!({"token": "t", "user_id": 7}),
        ))
        .unwrap();
        assert_eq!(origin, "https://api.example.com");
    }

    #[test]
    fn newapi_needs_token_or_cookie_and_user_id() {
        assert!(validate(&input(KIND_NEWAPI, serde_json::json!({"user_id": 7}))).is_err());
        assert!(validate(&input(KIND_NEWAPI, serde_json::json!({"token": "t"}))).is_err());
        assert!(
            validate(&input(
                KIND_NEWAPI,
                serde_json::json!({"cookie": "session=x", "user_id": 7})
            ))
            .is_ok()
        );
    }

    #[test]
    fn zepp_needs_a_password() {
        assert!(validate(&input(KIND_ZEPP, serde_json::json!({"username": "a"}))).is_err());
        assert!(
            validate(&input(
                KIND_ZEPP,
                serde_json::json!({"username": "a", "password": "p"})
            ))
            .is_ok()
        );
    }

    #[test]
    fn tasks_map_to_the_credential_they_need() {
        assert_eq!(
            key_for("site-checkin", Some("conn-1"), "task-1"),
            (KIND_NEWAPI.to_string(), "conn-1".to_string())
        );
        assert_eq!(
            key_for("site-checkin", None, "task-1"),
            (KIND_NEWAPI.to_string(), "task-1".to_string())
        );
        assert_eq!(
            key_for("zepp-step", Some("conn-9"), "task-1"),
            (KIND_ZEPP.to_string(), ZEPP_SUBJECT.to_string())
        );
    }

    #[test]
    fn unknown_kind_and_bad_url_are_rejected() {
        assert!(validate(&input("other", serde_json::json!({}))).is_err());
        let mut bad = input(KIND_ZEPP, serde_json::json!({"password": "p"}));
        bad.origin = "ftp://x".into();
        assert!(validate(&bad).is_err());
    }
}
