//! WorkBuddy 与星驰的令牌续期与 401 兜底。
//!
//! 两者都是「短期 access_token + 滚动 refresh_token」模型。原有逻辑只看凭据里记的
//! `expires_at` 决定要不要提前续期；但旧凭据、上游没回过期时间时该字段为 0，判定为
//! 「先试再说」。若此时令牌其实已经过期，签到状态接口回 401，任务会被直接判成
//! 「需重新授权」—— 而凭据里明明还有可用的 refresh_token，本来可以自动续期。
//!
//! 这里补的兜底：首次查询返回 needs-auth 且凭据带 refresh_token 时，先续期（整份写回，
//! 上游会轮换 refresh_token）、再用新令牌重跑一次。只有续期本身失败才回「需重新授权」，
//! 原有主动续期（快到期的）路径与失败文案保持不变。

use super::*;
use crate::daily::{Site, WorkbuddyAuth};
use crate::minimax_login::MinimaxAuth;
use crate::xingchi_login::XingchiAuth;

#[cfg(test)]
#[path = "site_auth_tests.rs"]
mod tests;

/// 执行一次站点签到所需的上下文。`origin` / `refresh_origin` 由调用方注入：
/// 生产固定为站点地址与登录域，测试指向本地 mock。
pub(super) struct SiteCtx<'a> {
    pub(super) pool: &'a SqlitePool,
    pub(super) keys: &'a Keyring,
    pub(super) tenant: TenantId,
    pub(super) device_id: i64,
    pub(super) cred_kind: &'a str,
    pub(super) subject: &'a str,
    pub(super) account: &'a str,
    pub(super) password: &'a str,
    pub(super) job: &'a Job,
    pub(super) payload: &'a Value,
    pub(super) site: Site,
    pub(super) origin: String,
    pub(super) refresh_origin: String,
    pub(super) allow_private: bool,
}

/// 续期失败的两种结果：`Unsaved` 表示令牌已轮换成功但存不回去（星驰必须作废本次结果），
/// `Failed` 表示续期请求被拒或网络失败。两者最终都映射成「需重新授权」。
enum RefreshError {
    Unsaved,
    Failed,
}

impl RefreshError {
    fn detail(self, auth_expired: &str, unsaved: &str) -> String {
        match self {
            Self::Failed => auth_expired.to_string(),
            Self::Unsaved => unsaved.to_string(),
        }
    }
}

async fn refresh_workbuddy(
    ctx: &SiteCtx<'_>,
    client: &reqwest::Client,
    auth: &WorkbuddyAuth,
) -> std::result::Result<WorkbuddyAuth, RefreshError> {
    match crate::workbuddy_login::refresh_at(client, ctx.site, &ctx.refresh_origin, auth).await {
        Ok(next) => {
            // 上游轮换了 refreshToken，必须整份存回去，否则下次续期用旧的会失败。
            if let Err(e) = credentials::rewrite_workbuddy(
                ctx.pool,
                ctx.keys,
                ctx.tenant,
                ctx.device_id,
                ctx.cred_kind,
                ctx.subject,
                &next,
            )
            .await
            {
                tracing::warn!(
                    "账号 {}:{} 续期结果存回失败: {e:#}",
                    ctx.device_id,
                    ctx.subject
                );
            }
            Ok(next)
        }
        Err(e) => {
            tracing::warn!("账号 {}:{} 续期失败: {e:#}", ctx.device_id, ctx.subject);
            Err(RefreshError::Failed)
        }
    }
}

async fn refresh_xingchi(
    ctx: &SiteCtx<'_>,
    client: &reqwest::Client,
    auth: &XingchiAuth,
) -> std::result::Result<XingchiAuth, RefreshError> {
    match crate::xingchi_login::renew_at(client, Site::Xingchi, &ctx.refresh_origin, auth).await {
        Ok(next) => {
            // refresh_token 每次轮换，整份写回，否则下一次续期必然失败。
            if let Err(e) = credentials::rewrite_xingchi(
                ctx.pool,
                ctx.keys,
                ctx.tenant,
                ctx.device_id,
                ctx.cred_kind,
                ctx.subject,
                &next,
            )
            .await
            {
                tracing::warn!(
                    "账号 {}:{} 星驰续期结果存回失败: {e:#}",
                    ctx.device_id,
                    ctx.subject
                );
                return Err(RefreshError::Unsaved);
            }
            Ok(next)
        }
        Err(e) => {
            tracing::warn!("账号 {}:{} 星驰续期失败: {e:#}", ctx.device_id, ctx.subject);
            Err(RefreshError::Failed)
        }
    }
}

/// 按凭据串行化 MiniMax 续期的进程内锁。键是租户 + 设备 + 凭据类型 + 账号；
/// 用 Weak 持有，凭据不再续期后锁对象自动释放，不随账号数无限增长。
fn minimax_refresh_lock(key: String) -> Arc<tokio::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    static LOCKS: OnceLock<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    map.insert(key, Arc::downgrade(&lock));
    lock
}

async fn refresh_minimax(
    ctx: &SiteCtx<'_>,
    client: &reqwest::Client,
    auth: &MinimaxAuth,
) -> std::result::Result<MinimaxAuth, RefreshError> {
    // refresh_token 是轮换制：同一账号的两个任务同时续期时，后到的那次会拿着已作废的
    // 旧令牌去换，把账号打成「需重新授权」。这里按凭据加锁，拿到锁后先看库里是不是
    // 已经被别的任务刷新过——是就直接复用，不再重复请求续期接口。
    let lock = minimax_refresh_lock(format!(
        "{}:{}:{}:{}",
        ctx.tenant.0, ctx.device_id, ctx.cred_kind, ctx.subject
    ));
    let _guard = lock.lock().await;
    if let Ok(Some(opened)) = credentials::open(
        ctx.pool,
        ctx.keys,
        ctx.tenant,
        ctx.device_id,
        ctx.cred_kind,
        ctx.subject,
    )
    .await
    {
        let latest = MinimaxAuth::from_payload(&opened.payload);
        if !latest.refresh_token.is_empty() && latest.refresh_token != auth.refresh_token {
            return Ok(latest);
        }
    }
    match crate::minimax_login::renew_at(client, &ctx.refresh_origin, auth).await {
        Ok(next) => {
            // refresh_token 每次轮换，整份写回，否则下一次续期必然失败。
            if let Err(e) = credentials::rewrite_minimax(
                ctx.pool,
                ctx.keys,
                ctx.tenant,
                ctx.device_id,
                ctx.cred_kind,
                ctx.subject,
                &next,
            )
            .await
            {
                tracing::warn!(
                    "账号 {}:{} MiniMax 续期结果存回失败: {e:#}",
                    ctx.device_id,
                    ctx.subject
                );
                return Err(RefreshError::Unsaved);
            }
            Ok(next)
        }
        Err(e) => {
            tracing::warn!(
                "账号 {}:{} MiniMax 续期失败: {e:#}",
                ctx.device_id,
                ctx.subject
            );
            Err(RefreshError::Failed)
        }
    }
}

async fn call_minimax(
    ctx: &SiteCtx<'_>,
    client: &reqwest::Client,
    auth: &MinimaxAuth,
) -> Result<Verdict> {
    let api = crate::daily::Api::new(ctx.site, client.clone(), &auth.token).at_origin(&ctx.origin);
    super::job::run_daily(
        ctx.pool,
        ctx.tenant,
        &api,
        ctx.account,
        ctx.password,
        ctx.job,
    )
    .await
}

async fn call_workbuddy(
    ctx: &SiteCtx<'_>,
    client: &reqwest::Client,
    auth: &WorkbuddyAuth,
) -> Result<Verdict> {
    // token 拷一份再传：`Api` 要同时持有 `&str` 与 `WorkbuddyAuth`（后者已被移入）。
    let bearer = auth.token.clone();
    let api = crate::daily::Api::with_auth(ctx.site, client.clone(), &bearer, auth.clone())
        .at_origin(&ctx.origin);
    super::job::run_daily(
        ctx.pool,
        ctx.tenant,
        &api,
        ctx.account,
        ctx.password,
        ctx.job,
    )
    .await
}

async fn call_xingchi(
    ctx: &SiteCtx<'_>,
    client: &reqwest::Client,
    auth: &XingchiAuth,
) -> Result<Verdict> {
    let api = crate::daily::Api::new(ctx.site, client.clone(), &auth.token).at_origin(&ctx.origin);
    super::job::run_daily(
        ctx.pool,
        ctx.tenant,
        &api,
        ctx.account,
        ctx.password,
        ctx.job,
    )
    .await
}

/// WorkBuddy 两版：先按到期时间主动续期；若仍被判「需重新授权」且带 refresh_token，
/// 续期后重跑一次。
pub(super) async fn run_workbuddy(ctx: &SiteCtx<'_>) -> Result<Verdict> {
    let mut auth = WorkbuddyAuth::from_payload(ctx.payload);
    if auth.uid.is_empty() {
        return Ok(Verdict::NeedsAuth {
            detail: "这个账号是旧版授权，缺少用户 ID，请在桌面端重新登录".into(),
        });
    }
    let (client, _) = http::client_for(&ctx.origin, ctx.allow_private).await?;
    let mut refreshed = false;
    // 令牌快到期就先续期。续期失败按「要重新登录」处理：拿过期令牌去撞 401
    // 会把一次本可续期的情况误报成授权失效。
    if auth.needs_refresh(Utc::now().timestamp()) {
        match refresh_workbuddy(ctx, &client, &auth).await {
            Ok(next) => {
                auth = next;
                refreshed = true;
            }
            Err(e) => {
                return Ok(Verdict::NeedsAuth {
                    detail: e.detail(
                        "登录已过期，请在桌面端重新登录 WorkBuddy",
                        "登录已过期，请在桌面端重新登录 WorkBuddy",
                    ),
                });
            }
        }
    }
    let verdict = call_workbuddy(ctx, &client, &auth).await?;
    // 没有记过期时间（expires_at = 0）或上游提前作废了令牌时，首次请求才会撞 401。
    // 带 refresh_token 就续期一次再重试；刚主动续过就不再重复续，避免来回打续期接口。
    if matches!(verdict, Verdict::NeedsAuth { .. }) && !refreshed && !auth.refresh_token.is_empty()
    {
        tracing::info!(
            "账号 {}:{} 的 WorkBuddy 令牌被拒，尝试续期后重试",
            ctx.device_id,
            ctx.subject
        );
        return match refresh_workbuddy(ctx, &client, &auth).await {
            Ok(next) => call_workbuddy(ctx, &client, &next).await,
            Err(e) => Ok(Verdict::NeedsAuth {
                detail: e.detail(
                    "登录已过期，请在桌面端重新登录 WorkBuddy",
                    "登录已过期，请在桌面端重新登录 WorkBuddy",
                ),
            }),
        };
    }
    Ok(verdict)
}

/// MiniMax Code：OAuth 设备授权发的双令牌，access 短期、refresh 轮换。
/// 先按到期时间续期；首次请求被判 401 且带 refresh_token 时，续期后重跑一次。
pub(super) async fn run_minimax(ctx: &SiteCtx<'_>) -> Result<Verdict> {
    let mut auth = MinimaxAuth::from_payload(ctx.payload);
    let (client, _) = http::client_for(&ctx.origin, ctx.allow_private).await?;
    let mut refreshed = false;
    if auth.needs_refresh(Utc::now().timestamp()) {
        match refresh_minimax(ctx, &client, &auth).await {
            Ok(next) => {
                auth = next;
                refreshed = true;
            }
            Err(e) => {
                return Ok(Verdict::NeedsAuth {
                    detail: e.detail(
                        "MiniMax 授权已过期，请在桌面端重新登录",
                        "MiniMax 授权续期后无法保存，请在桌面端重新登录",
                    ),
                });
            }
        }
    } else if !auth.refreshable() && !crate::daily::valid(&auth.token) {
        return Ok(Verdict::NeedsAuth {
            detail: "MiniMax 凭据不可用，请在桌面端重新登录".into(),
        });
    }
    let verdict = call_minimax(ctx, &client, &auth).await?;
    if matches!(verdict, Verdict::NeedsAuth { .. }) && !refreshed && auth.refreshable() {
        tracing::info!(
            "账号 {}:{} 的 MiniMax 令牌被拒，尝试续期后重试",
            ctx.device_id,
            ctx.subject
        );
        return match refresh_minimax(ctx, &client, &auth).await {
            Ok(next) => call_minimax(ctx, &client, &next).await,
            Err(e) => Ok(Verdict::NeedsAuth {
                detail: e.detail(
                    "MiniMax 授权已过期，请在桌面端重新登录",
                    "MiniMax 授权续期后无法保存，请在桌面端重新登录",
                ),
            }),
        };
    }
    Ok(verdict)
}

/// 星驰：access_token 是短期 JWT，靠滚动 refresh_token 续命。先按到期时间续期；
/// 若仍被判「需重新授权」且带 refresh_token，续期后重跑一次。
pub(super) async fn run_xingchi(ctx: &SiteCtx<'_>) -> Result<Verdict> {
    let mut auth = XingchiAuth::from_payload(ctx.payload);
    let (client, _) = http::client_for(&ctx.origin, ctx.allow_private).await?;
    let mut refreshed = false;
    if auth.refreshable() {
        if auth.needs_refresh(Utc::now().timestamp()) {
            match refresh_xingchi(ctx, &client, &auth).await {
                Ok(next) => {
                    auth = next;
                    refreshed = true;
                }
                Err(e) => {
                    return Ok(Verdict::NeedsAuth {
                        detail: e.detail(
                            "星驰授权已过期，请在桌面端重新授权",
                            "星驰授权续期后无法保存，请在桌面端重新授权",
                        ),
                    });
                }
            }
        }
    } else if crate::daily::valid(ctx.payload["token"].as_str().unwrap_or_default()) {
        // 老格式：只有手填的 access_token。它一定会过期，但此刻还能用，
        // 就照常用；等它失效时下面的 401 会给出「重新授权」的提示。
        tracing::info!(
            "账号 {}:{} 的星驰凭据没有续期令牌，过期后需重新授权",
            ctx.device_id,
            ctx.subject
        );
    }
    let verdict = call_xingchi(ctx, &client, &auth).await?;
    if matches!(verdict, Verdict::NeedsAuth { .. }) && !refreshed && auth.refreshable() {
        tracing::info!(
            "账号 {}:{} 的星驰令牌被拒，尝试续期后重试",
            ctx.device_id,
            ctx.subject
        );
        return match refresh_xingchi(ctx, &client, &auth).await {
            Ok(next) => call_xingchi(ctx, &client, &next).await,
            Err(e) => Ok(Verdict::NeedsAuth {
                detail: e.detail(
                    "星驰授权已过期，请在桌面端重新授权",
                    "星驰授权续期后无法保存，请在桌面端重新授权",
                ),
            }),
        };
    }
    Ok(verdict)
}
