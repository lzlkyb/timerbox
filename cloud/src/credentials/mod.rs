//! 云端凭据：只存密文。界面上只看得到主体、标签与指纹，明文不出现在任何响应里。
//!
//! 主体（`subject`）就是桌面端的授权引用，任务镜像用同一个值找到自己的凭据。
//! 密文的 aad 绑定「用途 + 主体」，密文被挪到别的任务或别的用途上就解不开。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;

use crate::audit;
use crate::crypto::Keyring;
use crate::daily;
use crate::models::TenantId;

pub const KIND_NEWAPI: &str = "newapi-token";
pub const KIND_ZEPP: &str = "zepp-account";
/// Zepp 账号凭据的默认主体：旧任务（未绑定账号）与旧客户端都用它
pub const ZEPP_SUBJECT: &str = "default";

const MAX_PAYLOAD: usize = 8 * 1024;

/// 一条云端任务对应哪份凭据：(凭据类型, 主体)。
/// 站点签到按授权引用找，快照里没带授权引用的退回任务标识；
/// 刷步按任务绑定的账号找，未绑定或旧客户端退回 `default`。
/// 执行器按它取凭据，吊销设备时也按它判断一份凭据还有没有人在用。
pub fn key_for(
    kind: &str,
    connection: Option<&str>,
    task_local_id: &str,
    zepp_account: Option<&str>,
) -> (String, String) {
    if let Some(site) = daily::Site::from_kind(kind) {
        (site.credential().into(), task_local_id.into())
    } else if kind == "site-checkin" {
        (
            KIND_NEWAPI.to_string(),
            connection.unwrap_or(task_local_id).to_string(),
        )
    } else {
        let subject = zepp_account
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(ZEPP_SUBJECT);
        (KIND_ZEPP.to_string(), subject.to_string())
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
    if !matches!(input.kind.as_str(), KIND_NEWAPI | KIND_ZEPP)
        && daily::Site::from_credential(&input.kind).is_none()
    {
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
        kind if daily::Site::from_credential(kind).is_some() => {
            let site = daily::Site::from_credential(kind).unwrap();
            if input.origin != site.origin() {
                bail!("后台签到授权格式或服务地址无效");
            }
            // WorkBuddy 两版的身份不止一个令牌：计费接口还要 `X-User-Id` 与 `X-Domain`，
            // 只校验 token 会让一份「登不进去」的凭据被当成有效。手工填的旧格式
            // （只有 token）仍然接受，只是执行时会被挡成 401 并提示重新登录。
            let workbuddy_ok = |payload: &Value| {
                let auth = daily::WorkbuddyAuth::from_payload(payload);
                if !daily::valid(&auth.token) {
                    return false;
                }
                // uid 与 domain 要么都没有（旧格式），要么都齐且形状合法。
                // uid 不是数字：WorkBuddy 的账号标识是 UUID（见 `daily::valid_uid`）。
                let bare = auth.uid.is_empty() && auth.domain.is_empty();
                let full = daily::valid_uid(&auth.uid)
                    && !auth.domain.is_empty()
                    && auth.domain.len() <= 253
                    && auth
                        .domain
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
                bare || full
            };
            let valid = if site.is_workbuddy() {
                workbuddy_ok(&input.payload)
            } else if site.is_password() {
                // 账号密码登录写入的新格式（含 strategy / login / user_id）先走这条：
                // 它由桌面端刚刚登录换出来，形状由 `LoginAuth` 决定，不再按字段个数卡。
                let auth = crate::newapi_login::LoginAuth::from_payload(&input.payload);
                if input.payload.get("strategy").is_some() {
                    auth.ready() && auth.login.chars().count() <= 128
                } else {
                    // 老格式：`{token:"uid:令牌"}`，领取类多一行密码。
                    input.payload["token"]
                        .as_str()
                        .and_then(daily::agent::parts)
                        .is_some()
                        && if site == daily::Site::AgentrouterClaim {
                            obj.len() == 2
                                && obj
                                    .get("password")
                                    .and_then(Value::as_str)
                                    .is_some_and(daily::agent::valid_password)
                        } else {
                            obj.len() == 1
                        }
                }
            } else if site == daily::Site::Minimax {
                // MiniMax Code：OAuth 设备授权发的双令牌。凭据必须带 refresh_token
                // 才能自动续期；access 允许暂时为空（刚签发或刚轮换）。login 只做展示，
                // 可空。
                let auth = crate::minimax_login::MinimaxAuth::from_payload(&input.payload);
                auth.refreshable()
                    && (auth.token.is_empty() || daily::valid(&auth.token))
                    && auth.login.chars().count() <= 128
            } else if site == daily::Site::Xingchi {
                // 星驰是 sub2api：只有短期 access_token + 滚动 refresh_token，
                // 没有「长期访问令牌」。所以新格式必须认双令牌 —— 只认 `{token}`
                // 会让带续期令牌的凭据被判成格式非法，用户明明填对了也存不进去。
                //
                // 老格式（只有一个手填 access_token）继续放行：它在过期后会走
                // 「需要重新授权」的提示，不应该因为格式被静默拒绝。
                let auth = crate::xingchi_login::XingchiAuth::from_payload(&input.payload);
                if obj.get("refresh_token").is_some() {
                    auth.refreshable()
                        && (auth.token.is_empty() || daily::valid(&auth.token))
                        && auth.login.chars().count() <= 128
                } else {
                    obj.len() == 1
                        && obj
                            .get("token")
                            .and_then(Value::as_str)
                            .is_some_and(daily::valid)
                }
            } else if site == daily::Site::Modelscope {
                // 魔搭：静态 ms- 令牌，也兼容用户粘贴的整段 Cookie（只认其中的
                // m_session_id，其余字段由绑定/上传入口丢弃）。这里先归一化再
                // 校验，否则合法的 Cookie 串会因为含空格/分号被判格式非法。
                obj.len() == 1
                    && input
                        .payload
                        .get("token")
                        .and_then(Value::as_str)
                        .and_then(crate::modelscope::normalize)
                        .is_some()
            } else {
                obj.len() == 1
                    && obj
                        .get("token")
                        .and_then(Value::as_str)
                        .is_some_and(daily::valid)
            };
            if !valid {
                bail!("后台签到授权格式或服务地址无效");
            }
        }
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
    // 指纹是租户密钥的 HMAC：库被拿走也猜不出明文，换个租户也对不上同一个密码。
    // 这次改动之前存下的指纹仍是旧算法算的，只用于显示，不影响解密与撤销
    let fp = keys.fingerprint(tenant, payload.as_bytes())?;
    // 同一租户跨设备绑定时共用账号槽，换令牌不改变 New API 的账号键。
    let account = match input.kind.as_str() {
        kind if kind == daily::Site::AgentrouterClaim.credential() => input.payload["token"]
            .as_str()
            .and_then(daily::agent::parts)
            .context("领取授权无效")?
            .0
            .to_owned(),
        KIND_NEWAPI => input.payload["user_id"].to_string(),
        KIND_ZEPP => input.payload["username"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_lowercase(),
        _ => fp.clone(),
    };
    let account_key = if input.kind == daily::Site::AgentrouterClaim.credential() {
        keys.account_digest(tenant, account.as_bytes())?
    } else {
        keys.fingerprint(tenant, account.as_bytes())?
    };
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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut trial_mail = None;
    let mut trial_subject = None;
    if crate::trial::enabled_in(&mut tx).await?
        && crate::membership::effective_tier_in(&mut tx, tenant, now).await?
            == crate::membership::Tier::Free
    {
        let email: String = sqlx::query_scalar("SELECT email FROM tenants WHERE id=?")
            .bind(tenant.0)
            .fetch_one(&mut *tx)
            .await?;
        // 仅对已有的稳定业务标识做用途隔离的摘要。没有稳定标识时不使用密码、令牌或展示名替代。
        let stable = match input.kind.as_str() {
            KIND_ZEPP | KIND_NEWAPI => Some(account.clone()),
            kind if daily::Site::from_credential(kind).is_some_and(|site| site.is_workbuddy()) => {
                Some(daily::WorkbuddyAuth::from_payload(&input.payload).uid)
            }
            kind if daily::Site::from_credential(kind).is_some_and(|site| site.is_password()) => {
                let auth = crate::newapi_login::LoginAuth::from_payload(&input.payload);
                if auth.user_id > 0 {
                    Some(auth.user_id.to_string())
                } else {
                    daily::agent::parts(&auth.token).map(|(id, _)| id.to_owned())
                }
            }
            _ => None,
        };
        let scope = if input.kind == KIND_ZEPP { "" } else { &origin };
        if let Some(uid) = stable.filter(|u| !u.is_empty() && u != "null") {
            trial_subject = Some(
                keys.account_digest(
                    TenantId(0),
                    format!(
                        "trial-account:{scope}:{}:{}",
                        input.kind,
                        uid.trim().to_lowercase()
                    )
                    .as_bytes(),
                )?,
            );
        }
        let mail = keys.account_digest(
            TenantId(0),
            format!("trial-email:{}", email.trim().to_lowercase()).as_bytes(),
        )?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM credentials WHERE tenant_id=? AND device_id=? AND kind=? AND subject=?)"
        ).bind(tenant.0).bind(device).bind(&input.kind).bind(&subject).fetch_one(&mut *tx).await?;
        crate::trial::on_upload(
            &mut tx,
            tenant,
            trial_subject.as_deref().unwrap_or_default(),
            &mail,
            now,
            !exists,
        )
        .await?;
        trial_mail = Some(mail);
    }
    sqlx::query(
        "INSERT INTO credentials (tenant_id, device_id, kind, subject, ciphertext, key_version, \
         fingerprint, label, origin, created_at, account_key, trial_mail,trial_subject,trial_staged_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,?,?,?) \
         ON CONFLICT(tenant_id, device_id, kind, subject) DO UPDATE SET \
           ciphertext = excluded.ciphertext, key_version = excluded.key_version, \
           fingerprint = excluded.fingerprint, label = excluded.label, origin = excluded.origin, account_key = excluded.account_key, trial_mail=excluded.trial_mail,trial_subject=excluded.trial_subject, trial_staged_at=excluded.trial_staged_at",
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
    .bind(account_key).bind(&trial_mail).bind(trial_subject).bind(trial_mail.as_ref().map(|_| now))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if input.kind == KIND_ZEPP {
        // 凭据更新（密码或账号可能换了）：旧的登录令牌作废，下次执行按新凭据重新登录。
        // 不清的话会继续拿旧令牌刷步，改了密码也不生效。
        sqlx::query(
            "DELETE FROM zepp_tokens WHERE tenant_id = ? AND device_id = ? AND subject = ?",
        )
        .bind(tenant.0)
        .bind(device)
        .bind(&subject)
        .execute(pool)
        .await?;
    }
    audit::record(
        pool,
        Some(tenant),
        actor,
        "credential.upsert",
        &format!(
            "{} {label} {origin}",
            crate::labels::credential_label(&input.kind)
        ),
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

/// 用续期后的身份覆盖已存的 WorkBuddy 凭据。
///
/// 只换密文与指纹，不动 `device_id` / `subject` / `label` / `account_key`：
/// - 这是同一份授权的令牌轮换，不是换账号；
/// - 指纹变了要更新（它按明文算），否则看板上「同一个账号」会认不出来。
///
/// 上游每次续期都会轮换 refreshToken，所以**失败也必须让调用方知道**：
/// 存不回去意味着下次续期会用失效的令牌，用户下次就得重新登录。
pub async fn rewrite_workbuddy(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
    auth: &daily::WorkbuddyAuth,
) -> Result<()> {
    rewrite_auth(pool, keys, tenant, device, kind, subject, auth).await
}

/// 与 [`rewrite_workbuddy`] 同理，用于 MiniMax Code 的双令牌凭据。
pub async fn rewrite_minimax(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
    auth: &crate::minimax_login::MinimaxAuth,
) -> Result<()> {
    rewrite_auth(pool, keys, tenant, device, kind, subject, auth).await
}

/// 与 [`rewrite_workbuddy`] 同理，用于星驰的双令牌凭据。
pub async fn rewrite_xingchi(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
    auth: &crate::xingchi_login::XingchiAuth,
) -> Result<()> {
    rewrite_auth(pool, keys, tenant, device, kind, subject, auth).await
}

/// 令牌轮换的共用实现：两种凭据只差序列化出来的 JSON，落库动作完全一样。
async fn rewrite_auth<T: serde::Serialize>(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    device: i64,
    kind: &str,
    subject: &str,
    auth: &T,
) -> Result<()> {
    let payload = serde_json::to_string(auth).context("续期后的凭据无法序列化")?;
    let fp = keys.fingerprint(tenant, payload.as_bytes())?;
    let version = crate::settings::current_key_version(pool).await?;
    let sealed = keys.seal_at(tenant, version, &aad(kind, subject), payload.as_bytes())?;
    let done = sqlx::query(
        "UPDATE credentials SET ciphertext = ?, key_version = ?, fingerprint = ? \
         WHERE tenant_id = ? AND device_id = ? AND kind = ? AND subject = ?",
    )
    .bind(sealed)
    .bind(version)
    .bind(fp)
    .bind(tenant.0)
    .bind(device)
    .bind(kind)
    .bind(subject)
    .execute(pool)
    .await?
    .rows_affected();
    if done == 0 {
        bail!("凭据已被撤销，续期结果无处可存");
    }
    Ok(())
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
        // 撤销 Zepp 凭据时把它对应的登录令牌一并清掉：不然密文没了，缓存的 app_token
        // 还留在库里能继续刷步，等于撤销没生效。
        if kind == KIND_ZEPP {
            match device {
                Some(device) => {
                    sqlx::query(
                        "DELETE FROM zepp_tokens \
                         WHERE tenant_id = ? AND device_id = ? AND subject = ?",
                    )
                    .bind(tenant.0)
                    .bind(device)
                    .bind(subject)
                    .execute(pool)
                    .await?;
                }
                None => {
                    // 对应 `device_id IS NULL` 的旧凭据行；令牌表没有无归属的行，清空兜底
                    sqlx::query(
                        "DELETE FROM zepp_tokens \
                         WHERE tenant_id = ? AND subject = ? AND device_id IS NULL",
                    )
                    .bind(tenant.0)
                    .bind(subject)
                    .execute(pool)
                    .await?;
                }
            }
        }
        audit::record(
            pool,
            Some(tenant),
            actor,
            "credential.revoke",
            &format!("{} {subject}", crate::labels::credential_label(kind)),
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
mod tests;
