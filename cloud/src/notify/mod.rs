//! 通知：邮件（SMTP）与 Webhook。先入库排队，后台投递。
//!
//! - 免打扰：任一启用渠道处于免打扰时段，整条通知推迟到时段结束再发；
//! - 去重：同一任务、同一结论、同一业务日只排一条（队列里唯一）；
//! - 重试：投递失败按 10 分钟递增退避，五次后放弃并在页面上显示原因；
//! - 分级：成功类（info）只在渠道勾选「成功也通知」时发，告警类（alert）总是发。
//!
//! Webhook 地址是租户填的，按不可信输入处理：只允许公网 https 地址（见 [`crate::http`]）。

use crate::config::Config;
use crate::crypto::Keyring;
use crate::http;
use crate::models::TenantId;
use anyhow::{Context, Result, anyhow, bail};
use chrono::{Timelike, Utc};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqlitePool;

mod deliver;

pub use deliver::*;

pub const KIND_WEBHOOK: &str = "webhook";

pub const KIND_SMTP: &str = "smtp";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChannelConfig {
    /// Webhook
    #[serde(default)]
    pub url: String,
    /// generic | wecom | feishu | dingtalk
    #[serde(default = "default_format")]
    pub format: String,
    /// SMTP
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    /// tls（465 隐式）| starttls（587）| none（只用于内网中继）
    #[serde(default = "default_security")]
    pub security: String,
    #[serde(default)]
    pub notify_success: bool,
    /// 免打扰时段，如 23:00 → 08:00；空表示不设
    #[serde(default)]
    pub quiet_start: String,
    #[serde(default)]
    pub quiet_end: String,
    #[serde(default = "default_tz")]
    pub timezone: String,
}

fn default_format() -> String {
    "generic".into()
}

fn default_security() -> String {
    "starttls".into()
}

impl ChannelConfig {
    /// 给模板用：按字段名比较枚举值，避免在模板里拿 String 和字面量比。
    pub fn is(&self, field: &str, value: &str) -> bool {
        match field {
            "format" => self.format == value,
            "security" => self.security == value,
            _ => false,
        }
    }
}

fn default_tz() -> String {
    "Asia/Shanghai".into()
}

/// 手写 Default：serde 的默认值函数不会自动变成 `Default::default()`，
/// 而代码里多处用 `ChannelConfig::default()` 起步，时区/格式/加密方式必须有值。
impl Default for ChannelConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            format: default_format(),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: String::new(),
            from: String::new(),
            to: String::new(),
            security: default_security(),
            notify_success: false,
            quiet_start: String::new(),
            quiet_end: String::new(),
            timezone: default_tz(),
        }
    }
}

fn aad(kind: &str) -> Vec<u8> {
    format!("channel:{kind}").into_bytes()
}

fn parse_hhmm(s: &str) -> Option<u32> {
    if s.trim().is_empty() {
        return Some(0);
    }
    let (h, m) = s.trim().split_once(':')?;
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

pub fn validate(kind: &str, cfg: &ChannelConfig) -> Result<()> {
    match kind {
        KIND_WEBHOOK => {
            let url =
                url::Url::parse(cfg.url.trim()).map_err(|_| anyhow!("Webhook 地址不是合法 URL"))?;
            if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
                bail!("Webhook 地址必须是 http(s) URL");
            }
            if !matches!(
                cfg.format.as_str(),
                "generic" | "wecom" | "feishu" | "dingtalk"
            ) {
                bail!("不支持的 Webhook 格式");
            }
        }
        KIND_SMTP => {
            if cfg.host.trim().is_empty() {
                bail!("SMTP 服务器地址不能为空");
            }
            if !crate::auth::valid_email(cfg.to.trim()) {
                bail!("收件邮箱格式不对");
            }
            if cfg.from.trim().is_empty() {
                bail!("发件地址不能为空");
            }
            if !matches!(cfg.security.as_str(), "tls" | "starttls" | "none") {
                bail!("SMTP 加密方式只能是 tls / starttls / none");
            }
        }
        _ => bail!("不支持的通知渠道"),
    }
    if parse_hhmm(&cfg.quiet_start).is_none() || parse_hhmm(&cfg.quiet_end).is_none() {
        bail!("免打扰时间格式应为 HH:MM");
    }
    if cfg.quiet_start.trim().is_empty() != cfg.quiet_end.trim().is_empty() {
        bail!("免打扰需要同时填开始和结束时间");
    }
    if cfg.timezone.parse::<chrono_tz::Tz>().is_err() {
        bail!("时区写法不对，例如 Asia/Shanghai");
    }
    Ok(())
}

pub async fn upsert(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    actor: &str,
    kind: &str,
    cfg: &ChannelConfig,
) -> Result<()> {
    validate(kind, cfg)?;
    let plain = serde_json::to_vec(cfg)?;
    let version = crate::settings::current_key_version(pool).await?;
    let sealed = keys.seal_at(tenant, version, &aad(kind), &plain)?;
    let now = Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO channels (tenant_id, kind, config_enc, enabled, created_at, key_version) \
         VALUES (?, ?, ?, 1, ?, ?) \
         ON CONFLICT(tenant_id, kind) DO UPDATE SET config_enc = excluded.config_enc, \
           enabled = 1, key_version = excluded.key_version",
    )
    .bind(tenant.0)
    .bind(kind)
    .bind(sealed)
    .bind(now)
    .bind(version)
    .execute(pool)
    .await?;
    crate::audit::record(
        pool,
        Some(tenant),
        actor,
        "channel.upsert",
        &crate::labels::credential_label(kind),
    )
    .await?;
    Ok(())
}

pub async fn set_enabled(
    pool: &SqlitePool,
    tenant: TenantId,
    kind: &str,
    enabled: bool,
) -> Result<()> {
    sqlx::query("UPDATE channels SET enabled = ? WHERE tenant_id = ? AND kind = ?")
        .bind(enabled)
        .bind(tenant.0)
        .bind(kind)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn remove(pool: &SqlitePool, tenant: TenantId, kind: &str) -> Result<()> {
    sqlx::query("DELETE FROM channels WHERE tenant_id = ? AND kind = ?")
        .bind(tenant.0)
        .bind(kind)
        .execute(pool)
        .await?;
    Ok(())
}

async fn enabled_channels<'e>(
    db: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    keys: &Keyring,
    tenant: TenantId,
) -> Result<Vec<(String, ChannelConfig)>> {
    let rows: Vec<(String, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT kind, config_enc, key_version FROM channels WHERE tenant_id = ? AND enabled = 1",
    )
    .bind(tenant.0)
    .fetch_all(db)
    .await?;
    let mut out = Vec::new();
    for (kind, sealed, version) in rows {
        let plain = keys.open_at(tenant, version, &aad(&kind), &sealed)?;
        let cfg: ChannelConfig = serde_json::from_slice(&plain).context("渠道配置不是合法 JSON")?;
        out.push((kind, cfg));
    }
    Ok(out)
}

/// 页面上给人看的渠道：只显示脱敏目标，不显示密码。
#[derive(Debug, Clone, Serialize)]
pub struct ChannelView {
    pub kind: String,
    pub enabled: bool,
    pub target: String,
    pub notify_success: bool,
    pub quiet: String,
    pub configured: ChannelConfig,
}

pub async fn list(pool: &SqlitePool, keys: &Keyring, tenant: TenantId) -> Result<Vec<ChannelView>> {
    let rows: Vec<(String, Vec<u8>, bool, i64)> = sqlx::query_as(
        "SELECT kind, config_enc, enabled, key_version FROM channels WHERE tenant_id = ? ORDER BY kind",
    )
    .bind(tenant.0)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (kind, sealed, enabled, version) in rows {
        let plain = keys.open_at(tenant, version, &aad(&kind), &sealed);
        let cfg: ChannelConfig = plain
            .ok()
            .and_then(|p| serde_json::from_slice(&p).ok())
            .unwrap_or_default();
        let target = match kind.as_str() {
            KIND_WEBHOOK => url::Url::parse(&cfg.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default(),
            _ => cfg.to.clone(),
        };
        let quiet = if cfg.quiet_start.is_empty() {
            String::new()
        } else {
            format!("{} - {}", cfg.quiet_start, cfg.quiet_end)
        };
        let mut shown = cfg.clone();
        shown.password = String::new();
        out.push(ChannelView {
            kind,
            enabled,
            target,
            notify_success: cfg.notify_success,
            quiet,
            configured: shown,
        });
    }
    Ok(out)
}

/// 通知投递独立循环：与执行器分开，慢 SMTP 不拖调度，慢作业也不拖通知。
pub async fn run_forever(state: std::sync::Arc<crate::state::AppState>) {
    let pool = state.pool.clone();
    let keys = state.keys.clone();
    let cfg = state.config.clone();
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = state.workers.shutdown() => break,
            _ = ticker.tick() => {}
        }
        let result = deliver::deliver_batch(&pool, &keys, &cfg, Some(&state.workers)).await;
        state
            .workers
            .record(crate::workers::Worker::Notify, result.is_ok());
        if let Err(e) = result {
            tracing::warn!("通知投递失败: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests;
