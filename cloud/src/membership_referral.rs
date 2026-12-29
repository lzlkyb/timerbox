//! 老用户推荐奖励（方案 §3.11）。
//!
//! 规则：
//! - 每个普通正常账号可生成自己的推荐码（与管理员邀请码分开，不改变注册套餐）；
//! - 新用户注册时可选填推荐码，绑定推荐关系（一个被邀请人只能绑定一次；无效码或
//!   不符合条件的邀请人不阻止普通注册，只是不建立关系）；会员开关关闭时不建立关系；
//! - 有效条件：新用户完成注册后，**首次成功绑定设备或完成一次云端任务**即达成；
//! - 达成时给邀请人发 `reward_days` 天 `reward_tier`（默认 7 天 Starter）：
//!   接续邀请人当前会员有效期末，没有有效会员时从发放时刻开始；
//!   不创建订单、不自动续费、不消耗首购资格，流水 `source = 'referral'`；
//! - 每位邀请人每自然月最多奖励 `monthly_limit` 人（默认 5 人），按统一计量时区的
//!   自然月统计达成时间；绑定时锁定当时的规则（档位/天数/月上限/版本），之后改规则
//!   只影响新关系；
//! - 风控：管理员可撤销已发放的奖励（未使用的部分收回并保留流水记录），并把邀请人
//!   标记为限制参与；被限制账号不能再生成推荐码、其待达成关系在达成时直接拦截；
//!   共享 IP 只作为复核提示记录，不单独作为作弊判定；用户可提交申诉由管理员复核；
//! - 幂等：`membership_referrals.invitee_id` 唯一，达成只在 `status='pending'` 时迁移；
//!   `subscriptions(tenant_id, source, source_ref)` 唯一兜底不重复发放。

use anyhow::{Result, bail};
use chrono::{Datelike, TimeZone, Utc};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::auth;
use crate::billing::{self, GrantSpec};
use crate::membership::{self, Tier};
use crate::models::TenantId;

/// 奖励档位与天数默认值（方案 §3.11 调整后：7 天 Starter）。
pub const REWARD_TIER: Tier = Tier::Starter;
pub const REWARD_DAYS: i64 = 7;
/// 每位邀请人每自然月最多奖励人数。
pub const DEFAULT_MONTHLY_LIMIT: i64 = 5;
/// 规则版本：锁在推荐关系行上，规则变化时递增。
pub const RULE_VERSION: &str = "v1";

/// `settings` 中的可调规则键（管理员可改；只影响之后新建立的推荐关系）。
pub const MONTHLY_LIMIT_KEY: &str = "referral_monthly_limit";
pub const REWARD_DAYS_KEY: &str = "referral_reward_days";

pub const MAX_MONTHLY_LIMIT: i64 = 50;
pub const MAX_REWARD_DAYS: i64 = 30;

/// 同一邀请人名下、同一注册 IP 在 24 小时内的新增关系达到该数时，管理端给出复核提示。
/// 只是提示，不自动拦截（共享网络/IP 不能单独作为作弊判定依据）。
pub const SAME_IP_HINT_COUNT: i64 = 3;

/// 推荐关系行。
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Referral {
    pub id: i64,
    pub inviter_id: i64,
    pub invitee_id: i64,
    pub code_hash: String,
    pub rule_version: String,
    pub reward_tier: String,
    pub reward_days: i64,
    pub monthly_limit: i64,
    pub status: String,
    pub achievement_by: String,
    pub achieved_at: Option<i64>,
    pub reward_status: String,
    pub reward_start_at: Option<i64>,
    pub reward_end_at: Option<i64>,
    pub risk_status: String,
    pub risk_reason: String,
    pub signup_ip: String,
    pub appeal_note: String,
    pub appealed_at: i64,
    pub note: String,
    pub created_at: i64,
    pub updated_at: i64,
}

const SELECT_REFERRAL: &str = "SELECT id, inviter_id, invitee_id, code_hash, rule_version, reward_tier, \
    reward_days, monthly_limit, status, achievement_by, achieved_at, reward_status, \
    reward_start_at, reward_end_at, risk_status, risk_reason, signup_ip, appeal_note, \
    appealed_at, note, created_at, updated_at FROM membership_referrals";

/// 当前管理员配置的规则（未设置或越界时回落默认值）。
#[derive(Debug, Clone)]
pub struct Rule {
    pub version: String,
    pub tier: Tier,
    pub days: i64,
    pub monthly_limit: i64,
}

pub async fn rule(pool: &SqlitePool) -> Result<Rule> {
    if crate::trial::enabled(pool).await? {
        return Ok(Rule {
            version: "purchase-v2".into(),
            tier: REWARD_TIER,
            days: 7,
            monthly_limit: 3,
        });
    }
    let limit = setting_i64(pool, MONTHLY_LIMIT_KEY, DEFAULT_MONTHLY_LIMIT).await?;
    let days = setting_i64(pool, REWARD_DAYS_KEY, REWARD_DAYS).await?;
    Ok(Rule {
        version: RULE_VERSION.to_string(),
        tier: REWARD_TIER,
        days: days.clamp(1, MAX_REWARD_DAYS),
        monthly_limit: limit.clamp(0, MAX_MONTHLY_LIMIT),
    })
}

async fn setting_i64(pool: &SqlitePool, key: &str, default: i64) -> Result<i64> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(raw
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(default))
}

/// 邮箱脱敏：保留首字符与域名（`a***@example.com`），用于通知与推荐记录。
pub fn mask_email(email: &str) -> String {
    let e = email.trim();
    let Some((local, domain)) = e.split_once('@') else {
        return "***".into();
    };
    let first: String = local.chars().take(1).collect();
    format!("{first}***@{domain}")
}

/// 账号是否是「有效普通账号」（正常状态、非管理员、非测试邮箱）。
async fn account_check(pool: &SqlitePool, tenant: i64) -> Result<Option<(String, bool, bool)>> {
    let row: Option<(String, String, i64)> =
        sqlx::query_as("SELECT email, status, is_admin FROM tenants WHERE id = ?")
            .bind(tenant)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(email, status, is_admin)| (email, status == "active", is_admin != 0)))
}

async fn is_flagged(pool: &SqlitePool, tenant: i64) -> Result<Option<(bool, String)>> {
    let row: Option<(i64, String)> =
        sqlx::query_as("SELECT flagged, reason FROM referral_flags WHERE tenant_id = ?")
            .bind(tenant)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(f, r)| (f != 0, r)))
}

/// 生成（或读取）某租户的推荐码。非普通账号、被限制参与时拒绝。
pub async fn ensure_code(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<String> {
    let Some((email, active, admin)) = account_check(pool, tenant.0).await? else {
        bail!("账号不存在");
    };
    if !active || admin || crate::membership_gifts::is_test_email(&email) {
        bail!("只有有效的普通账号才能生成推荐码");
    }
    if let Some((true, _)) = is_flagged(pool, tenant.0).await? {
        bail!("当前账号已被限制参与推荐活动，无法生成推荐码；如有异议可提交申诉");
    }
    if let Some(code) = code_for(pool, tenant).await? {
        return Ok(code);
    }
    for _ in 0..8 {
        let code = auth::new_invite_code();
        let r = sqlx::query(
            "INSERT OR IGNORE INTO referral_codes (tenant_id, code, created_at) VALUES (?, ?, ?)",
        )
        .bind(tenant.0)
        .bind(&code)
        .bind(now)
        .execute(pool)
        .await?;
        if r.rows_affected() == 1 {
            audit::record(
                pool,
                Some(tenant),
                &email,
                "membership.referral.code",
                "生成推荐码",
            )
            .await?;
            return Ok(code);
        }
        if let Some(existing) = code_for(pool, tenant).await? {
            return Ok(existing);
        }
        // 冲突只可能来自推荐码撞车：重试
    }
    bail!("生成推荐码失败，请稍后重试")
}

pub async fn code_for(pool: &SqlitePool, tenant: TenantId) -> Result<Option<String>> {
    let code: Option<String> =
        sqlx::query_scalar("SELECT code FROM referral_codes WHERE tenant_id = ?")
            .bind(tenant.0)
            .fetch_optional(pool)
            .await?;
    Ok(code)
}

/// 注册时绑定推荐关系（方案 §8：`referral_code` 可选，无效码不阻止注册）。
///
/// 返回 `true` 表示已建立新关系；会员开关关闭、推荐码无效、邀请人不符合条件、
/// 被邀请人不符合条件或已绑定过时返回 `false`。任何失败都不影响注册结果。
pub async fn bind_on_register(
    pool: &SqlitePool,
    invitee: TenantId,
    raw_code: &str,
    signup_ip: Option<&str>,
    now: i64,
) -> Result<bool> {
    let code = auth::normalize_code(raw_code);
    if code.is_empty() {
        return Ok(false);
    }
    if code.len() != 8 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Ok(false);
    }
    if !membership::enabled(pool).await? {
        return Ok(false);
    }
    // 被邀请人本身也必须是有效普通账号（注册流程刚建出来的，防御性校验）
    let Some((invitee_email, invitee_active, invitee_admin)) =
        account_check(pool, invitee.0).await?
    else {
        return Ok(false);
    };
    if !invitee_active || invitee_admin || crate::membership_gifts::is_test_email(&invitee_email) {
        return Ok(false);
    }
    // 推荐码 → 邀请人
    let inviter: Option<i64> =
        sqlx::query_scalar("SELECT tenant_id FROM referral_codes WHERE code = ?")
            .bind(&code)
            .fetch_optional(pool)
            .await?;
    let Some(inviter_id) = inviter else {
        return Ok(false);
    };
    if inviter_id == invitee.0 {
        return Ok(false);
    }
    let Some((inviter_email, inviter_active, inviter_admin)) =
        account_check(pool, inviter_id).await?
    else {
        return Ok(false);
    };
    if !inviter_active || inviter_admin || crate::membership_gifts::is_test_email(&inviter_email) {
        return Ok(false);
    }
    if let Some((true, _)) = is_flagged(pool, inviter_id).await? {
        return Ok(false);
    }
    let r = rule(pool).await?;
    let ip = signup_ip
        .map(|s| s.chars().take(64).collect::<String>())
        .unwrap_or_default();
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO membership_referrals \
         (inviter_id, invitee_id, code_hash, rule_version, reward_tier, reward_days, monthly_limit, \
          status, reward_status, risk_status, signup_ip, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', 'none', 'clean', ?, ?, ?)",
    )
    .bind(inviter_id)
    .bind(invitee.0)
    .bind(auth::token_hash(&code))
    .bind(&r.version)
    .bind(r.tier.as_str())
    .bind(r.days)
    .bind(r.monthly_limit)
    .bind(&ip)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Ok(false);
    }
    // 新用户看到推荐来源与自己的注册福利（推荐奖励不减少新用户福利）
    let _ = crate::notices::create(
        pool,
        invitee.0,
        "membership",
        &format!("referral:invite:{}", invitee.0),
        "已通过好友推荐注册",
        &format!(
            "推荐来源：{}。{}",
            mask_email(&inviter_email),
            if r.version == "purchase-v2" {
                "首次付费后，邀请人可获得推荐奖励。"
            } else {
                "注册福利不变，首次绑定设备或完成云端任务后邀请人可获得奖励。"
            }
        ),
        now,
    )
    .await;
    Ok(true)
}

/// 新用户首次绑定设备（桌面端 App 注册设备或网页配对码配对）时调用：达成待定关系。
pub async fn on_device_bound(
    pool: &SqlitePool,
    invitee: TenantId,
    now: i64,
) -> Result<Option<Referral>> {
    achieve(pool, invitee, "device", now).await
}

/// 新用户首次完成一次云端任务（作业 `status='done'`）时调用：达成待定关系。
pub async fn on_cloud_task_done(
    pool: &SqlitePool,
    invitee: TenantId,
    now: i64,
) -> Result<Option<Referral>> {
    achieve(pool, invitee, "cloud_task", now).await
}

/// 达成推荐关系并（在满足条件时）发放奖励。只在关系仍是 `pending` 时生效，
/// 返回迁移后的关系行；没有待达成关系或已命中风控（`rejected`）时返回 `None`。
pub async fn achieve(
    pool: &SqlitePool,
    invitee: TenantId,
    by: &str,
    now: i64,
) -> Result<Option<Referral>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<Referral> = sqlx::query_as(&format!(
        "{SELECT_REFERRAL} WHERE invitee_id = ? AND status = 'pending'"
    ))
    .bind(invitee.0)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(mut rel) = row else {
        tx.rollback().await.ok();
        return Ok(None);
    };
    if crate::trial::enabled_in(&mut tx).await? {
        if by != "purchase" {
            return Ok(None);
        }
        let order: Option<String> = sqlx::query_scalar(
            "SELECT order_no FROM billing_orders WHERE tenant_id=? AND status='paid'
             AND paid_at>=? AND paid_cents>0 ORDER BY paid_at,order_no LIMIT 1",
        )
        .bind(invitee.0)
        .bind(rel.created_at)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(order) = order else { return Ok(None) };
        sqlx::query(
            "UPDATE membership_referrals SET reward_days=7,monthly_limit=3,rule_version='purchase-v2',
             reward_order_no=? WHERE id=?"
        ).bind(order).bind(rel.id).execute(&mut *tx).await?;
        rel.monthly_limit = 3;
        rel.reward_days = 7;
    }
    // 邀请人资格复核：非普通账号、测邮箱、被风控限制 → 拦截，不发奖励
    let inviter_row: Option<(String, String, i64)> =
        sqlx::query_as("SELECT email, status, is_admin FROM tenants WHERE id = ?")
            .bind(rel.inviter_id)
            .fetch_optional(&mut *tx)
            .await?;
    let flagged: Option<(i64, String)> =
        sqlx::query_as("SELECT flagged, reason FROM referral_flags WHERE tenant_id = ?")
            .bind(rel.inviter_id)
            .fetch_optional(&mut *tx)
            .await?;
    let block_reason = match &inviter_row {
        None => Some("邀请人账号不存在".to_string()),
        Some((email, status, is_admin)) => {
            if *is_admin != 0 {
                Some("管理员账号不参与推荐奖励".to_string())
            } else if status != "active" {
                Some("邀请人账号已停用".to_string())
            } else if crate::membership_gifts::is_test_email(email) {
                Some("测试账号不参与推荐奖励".to_string())
            } else if let Some((f, reason)) = &flagged
                && *f != 0
            {
                Some(if reason.trim().is_empty() {
                    "邀请人已被限制参与推荐活动".to_string()
                } else {
                    format!("邀请人已被限制参与推荐活动：{reason}")
                })
            } else {
                None
            }
        }
    };
    let invitee_email: Option<String> =
        sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
            .bind(invitee.0)
            .fetch_optional(&mut *tx)
            .await?;
    let invitee_label = invitee_email
        .as_deref()
        .map(mask_email)
        .unwrap_or_else(|| format!("用户 #{}", invitee.0));

    if let Some(reason) = block_reason {
        sqlx::query(
            "UPDATE membership_referrals SET status = 'rejected', achievement_by = ?, achieved_at = ?, \
             reward_status = 'blocked', risk_status = 'blocked', risk_reason = ?, updated_at = ? \
             WHERE id = ? AND status = 'pending'",
        )
        .bind(by)
        .bind(now)
        .bind(&reason)
        .bind(now)
        .bind(rel.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let _ = audit::record(
            pool,
            Some(TenantId(rel.inviter_id)),
            "system:referral",
            "membership.referral.block",
            &format!("推荐关系 #{} 达成时命中风控：{reason}", rel.id),
        )
        .await;
        let out: Option<Referral> = sqlx::query_as(&format!("{SELECT_REFERRAL} WHERE id = ?"))
            .bind(rel.id)
            .fetch_optional(pool)
            .await?;
        return Ok(out);
    }

    // 月度上限：按邀请人、按统一计量时区的自然月统计已发放（含后来被撤销的，防重复占用）
    let tz_name = crate::usage::timezone_in(&mut tx)
        .await
        .unwrap_or_else(|_| crate::usage::DEFAULT_TIMEZONE.to_string());
    let (month_start, month_end) = month_window(&tz_name, now);
    let rewarded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM membership_referrals \
         WHERE inviter_id = ? AND reward_status IN ('granted','revoked') \
           AND achieved_at >= ? AND achieved_at < ?",
    )
    .bind(rel.inviter_id)
    .bind(month_start)
    .bind(month_end)
    .fetch_one(&mut *tx)
    .await?;
    let limit = rel.monthly_limit.max(0);
    if rewarded >= limit {
        sqlx::query(
            "UPDATE membership_referrals SET status = 'achieved', achievement_by = ?, achieved_at = ?, \
             reward_status = 'limit_reached', updated_at = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(by)
        .bind(now)
        .bind(now)
        .bind(rel.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let _ = crate::notices::create(
            pool,
            rel.inviter_id,
            "membership",
            &format!("referral:limit:{}", rel.id),
            "好友已完成有效注册，本月奖励名额已满",
            &format!(
                "好友 {invitee_label} 已完成有效注册。本月已奖励 {rewarded} 人（每月上限 {limit} 人），本次不再发放奖励；下个自然月达成的推荐可继续获得奖励。"
            ),
            now,
        )
        .await;
        let _ = audit::record(
            pool,
            Some(TenantId(rel.inviter_id)),
            "system:referral",
            "membership.referral.limit",
            &format!(
                "推荐关系 #{} 达成，但本月奖励已达上限（{rewarded}/{limit}），未发放",
                rel.id
            ),
        )
        .await;
        let out: Option<Referral> = sqlx::query_as(&format!("{SELECT_REFERRAL} WHERE id = ?"))
            .bind(rel.id)
            .fetch_optional(pool)
            .await?;
        return Ok(out);
    }

    let tier = Tier::from_plan(&rel.reward_tier).unwrap_or(REWARD_TIER);
    let source_ref = format!("referral:{}", rel.id);
    let (start, end) = billing::grant_subscription(
        &mut tx,
        GrantSpec {
            tenant_id: rel.inviter_id,
            tier,
            source: "referral",
            source_ref: &source_ref,
            base: 0,
            days: rel.reward_days,
            months: 0,
            now,
        },
    )
    .await?;
    sqlx::query(
        "UPDATE membership_referrals SET status = 'achieved', achievement_by = ?, achieved_at = ?, \
         reward_status = 'granted', reward_start_at = ?, reward_end_at = ?, updated_at = ? \
         WHERE id = ? AND status = 'pending'",
    )
    .bind(by)
    .bind(now)
    .bind(start)
    .bind(end)
    .bind(now)
    .bind(rel.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    // 站内通知（邀请人）+ 审计 + 续费/奖励到账后恢复暂停任务
    let tier_label = format!("{}（{}）", tier.display_name(), tier.subtitle());
    let achievement = match by {
        "purchase" => "首次付费",
        "device" => "首次绑定设备",
        _ => "完成一次云端任务",
    };
    let _ = crate::notices::create(
        pool,
        rel.inviter_id,
        "membership",
        &format!("referral:reward:{}", rel.id),
        &format!(
            "好友已{}，已获得 {} 天 {}",
            if by == "purchase" { "首次付费" } else { "完成有效注册" },
            rel.reward_days,
            tier.display_name()
        ),
        &format!(
            "好友 {invitee_label} 已达成推荐条件（{achievement}）。{tier_label} {} 天已到账，有效期 {} 至 {}。推荐奖励不创建订单、不自动续费，也不消耗首购优惠资格。",
            rel.reward_days,
            crate::bjtime::fmt_short(start),
            crate::bjtime::fmt_short(end),
        ),
        now,
    )
    .await;
    let _ = audit::record(
        pool,
        Some(TenantId(rel.inviter_id)),
        "system:referral",
        "membership.referral.reward",
        &format!(
            "推荐关系 #{}：{invitee_label} 达成推荐条件（{by}），发放 {} 天 {}，（{} 至 {}）",
            rel.id,
            rel.reward_days,
            tier.as_str(),
            crate::bjtime::fmt_short(start),
            crate::bjtime::fmt_short(end)
        ),
    )
    .await;
    if let Err(e) =
        crate::membership_downgrade::resume_if_covered(pool, TenantId(rel.inviter_id), now).await
    {
        tracing::warn!(
            "推荐奖励到账后恢复暂停任务失败 inviter={}: {e:#}",
            rel.inviter_id
        );
    }
    let out: Option<Referral> = sqlx::query_as(&format!("{SELECT_REFERRAL} WHERE id = ?"))
        .bind(rel.id)
        .fetch_optional(pool)
        .await?;
    Ok(out)
}

/// 按给定 IANA 时区计算 `now` 所在自然月的 `[start, end)`。
pub fn month_window(timezone: &str, now: i64) -> (i64, i64) {
    let tz: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    let Some(local) = chrono::DateTime::from_timestamp(now, 0).map(|t| t.with_timezone(&tz)) else {
        return (now, now);
    };
    let (year, month) = (local.year(), local.month());
    let next = if month == 12 {
        chrono::NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        chrono::NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    let start = chrono::NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|d| tz.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest())
        .map(|dt| dt.timestamp())
        .unwrap_or(now);
    let end = next
        .and_then(|d| tz.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest())
        .map(|dt| dt.timestamp())
        .unwrap_or(start + 30 * 86_400);
    (start, end)
}

/// 某邀请人本自然月已奖励人数（与达成判定同口径）。
async fn rewarded_in_month(pool: &SqlitePool, inviter: i64, start: i64, end: i64) -> Result<i64> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM membership_referrals \
         WHERE inviter_id = ? AND reward_status IN ('granted','revoked') \
           AND achieved_at >= ? AND achieved_at < ?",
    )
    .bind(inviter)
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;
    Ok(n)
}

async fn relations_for(pool: &SqlitePool, inviter: TenantId, limit: i64) -> Result<Vec<Value>> {
    let rows: Vec<Referral> = sqlx::query_as(&format!(
        "{SELECT_REFERRAL} WHERE inviter_id = ? ORDER BY created_at DESC, id DESC LIMIT ?"
    ))
    .bind(inviter.0)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let email: Option<String> = sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
            .bind(r.invitee_id)
            .fetch_optional(pool)
            .await?;
        out.push(relation_json(
            &r,
            email.as_deref().map(mask_email).as_deref().unwrap_or("***"),
        ));
    }
    Ok(out)
}

fn relation_json(r: &Referral, invitee_label: &str) -> Value {
    json!({
        "id": r.id,
        "invitee": invitee_label,
        "status": r.status,
        "achievement_by": r.achievement_by,
        "achieved_at": r.achieved_at,
        "reward_tier": r.reward_tier,
        "reward_days": r.reward_days,
        "monthly_limit": r.monthly_limit,
        "reward_status": r.reward_status,
        "reward_start_at": r.reward_start_at,
        "reward_end_at": r.reward_end_at,
        "risk_status": r.risk_status,
        "risk_reason": r.risk_reason,
        "rule_version": r.rule_version,
        "created_at": r.created_at,
    })
}

/// 用户的推荐页数据：推荐码、推荐链接、进度统计、规则与奖励记录。
pub async fn summary(
    pool: &SqlitePool,
    tenant: TenantId,
    base_url: &str,
    now: i64,
) -> Result<Value> {
    let enabled = membership::enabled(pool).await?;
    let r = rule(pool).await?;
    let tz = crate::usage::timezone(pool)
        .await
        .unwrap_or_else(|_| crate::usage::DEFAULT_TIMEZONE.to_string());
    let (month_start, month_end) = month_window(&tz, now);

    let account = account_check(pool, tenant.0).await?;
    let flagged = is_flagged(pool, tenant.0).await?;
    let code = code_for(pool, tenant).await?;
    let (eligible, reason) = match &account {
        None => (false, "账号不存在"),
        Some((email, active, admin)) => {
            if *admin {
                (false, "管理员账号不参与推荐奖励")
            } else if !*active {
                (false, "账号已停用")
            } else if crate::membership_gifts::is_test_email(email) {
                (false, "测试账号不参与推荐奖励")
            } else if let Some((true, why)) = &flagged {
                let _ = why;
                (false, "账号已被限制参与推荐活动")
            } else {
                (true, "")
            }
        }
    };

    let (invited, pending, achieved, rewarded, total_days): (i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT COUNT(*), \
                    COALESCE(SUM(CASE WHEN status = 'pending' THEN 1 ELSE 0 END), 0), \
                    COALESCE(SUM(CASE WHEN status = 'achieved' THEN 1 ELSE 0 END), 0), \
                    COALESCE(SUM(CASE WHEN reward_status = 'granted' THEN 1 ELSE 0 END), 0), \
                    COALESCE(SUM(CASE WHEN reward_status IN ('granted','revoked') THEN reward_days ELSE 0 END), 0) \
             FROM membership_referrals WHERE inviter_id = ?",
        )
        .bind(tenant.0)
        .fetch_one(pool)
        .await?;
    let this_month = rewarded_in_month(pool, tenant.0, month_start, month_end).await?;
    let remaining = (r.monthly_limit - this_month).max(0);
    let link = code
        .as_deref()
        .map(|c| format!("{}/register?ref={}", base_url.trim_end_matches('/'), c));
    let flag_info: Option<(String, i64, String)> = sqlx::query_as(
        "SELECT reason, appealed_at, appeal_note FROM referral_flags WHERE tenant_id = ?",
    )
    .bind(tenant.0)
    .fetch_optional(pool)
    .await?;
    let flag_reason = flagged
        .as_ref()
        .map(|(_, why)| why.clone())
        .unwrap_or_default();
    Ok(json!({
        "enabled": enabled,
        "eligible": eligible,
        "reason": reason,
        "flagged": flagged.as_ref().map(|(f, _)| *f).unwrap_or(false),
        "flag_reason": flag_reason,
        "appealed_at": flag_info.as_ref().map(|f| f.1).unwrap_or(0),
        "appeal_note": flag_info.as_ref().map(|f| f.2.clone()).unwrap_or_default(),
        "code": code,
        "link": link,
        "rule": {
            "version": r.version,
            "tier": r.tier.as_str(),
            "tier_name": r.tier.display_name(),
            "days": r.days,
            "monthly_limit": r.monthly_limit,
            "month_timezone": tz,
            "condition": if r.version=="purchase-v2" {"好友首次付费后发放奖励，退款后复核"} else {"新用户完成注册后，首次成功绑定设备或完成一次云端任务即达成"},
            "valid_for": "仅有效普通账号参与；管理员、测试账号、已封禁及被风控限制的账号不参与",
        },
        "stats": {
            "invited": invited,
            "pending": pending,
            "achieved": achieved,
            "rewarded": rewarded,
            "rewarded_this_month": this_month,
            "remaining_this_month": remaining,
            "total_reward_days": total_days,
        },
        "relations": relations_for(pool, tenant, 50).await?,
        "month_start": month_start,
        "month_end": month_end,
    }))
}

/// 被限制参与的用户提交申诉（写明理由），由管理员在推荐运营里复核。
pub async fn submit_appeal(
    pool: &SqlitePool,
    tenant: TenantId,
    actor_email: &str,
    note: &str,
    now: i64,
) -> Result<()> {
    let note = note.trim();
    if note.is_empty() {
        bail!("请填写申诉说明");
    }
    if note.chars().count() > 500 {
        bail!("申诉说明最多 500 字");
    }
    let flag: Option<(i64,)> =
        sqlx::query_as("SELECT flagged FROM referral_flags WHERE tenant_id = ?")
            .bind(tenant.0)
            .fetch_optional(pool)
            .await?;
    if !matches!(flag, Some((f,)) if f != 0) {
        bail!("当前账号没有被限制参与推荐活动，无需申诉");
    }
    sqlx::query("UPDATE referral_flags SET appeal_note = ?, appealed_at = ? WHERE tenant_id = ?")
        .bind(note)
        .bind(now)
        .bind(tenant.0)
        .execute(pool)
        .await?;
    audit::record(
        pool,
        Some(tenant),
        actor_email,
        "membership.referral.appeal",
        &format!("提交推荐风控申诉：{note}"),
    )
    .await?;
    Ok(())
}

/// 管理员调整推荐规则（月上限与奖励天数）：只影响之后新建立的推荐关系，
/// 已建立的关系保留绑定时锁定的规则版本与数值。
pub async fn admin_set_rule(
    pool: &SqlitePool,
    operator: &str,
    monthly_limit: i64,
    reward_days: i64,
) -> Result<Rule> {
    if crate::trial::enabled(pool).await? {
        bail!("限时体验启用后，好友首次付费奖励 7 天 Starter，每月最多 3 人");
    }
    if !(0..=MAX_MONTHLY_LIMIT).contains(&monthly_limit) {
        bail!("每月奖励人数上限需在 0–{MAX_MONTHLY_LIMIT} 之间");
    }
    if !(1..=MAX_REWARD_DAYS).contains(&reward_days) {
        bail!("奖励天数需在 1–{MAX_REWARD_DAYS} 之间");
    }
    crate::settings::set(pool, MONTHLY_LIMIT_KEY, &monthly_limit.to_string()).await?;
    crate::settings::set(pool, REWARD_DAYS_KEY, &reward_days.to_string()).await?;
    audit::record(
        pool,
        None,
        operator,
        "membership.referral.rule",
        &format!(
            "推荐规则：每月最多 {monthly_limit} 人，每人 {reward_days} 天 {}（仅影响之后新建立的推荐关系）",
            REWARD_TIER.as_str()
        ),
    )
    .await?;
    rule(pool).await
}

/// 管理员撤销一条推荐关系的奖励（方案 §3.11 风控撤销）：
/// - 奖励尚未用完的部分：把对应的 `referral` 订阅置 `suspended` 并写 `membership_events(adjust)`，
///   已过期的部分保留记录不追回；
/// - 关系改为 `reward_status='revoked'`、`risk_status='revoked'`，并限制邀请人继续参与推荐；
/// - 通知邀请人原因；不删除任何流水。
pub async fn admin_revoke(
    pool: &SqlitePool,
    operator: &str,
    referral_id: i64,
    note: &str,
    now: i64,
) -> Result<Value> {
    let note = note.trim();
    if note.is_empty() {
        bail!("撤销推荐奖励必须填写原因");
    }
    if note.chars().count() > 300 {
        bail!("原因最多 300 字");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rel: Option<Referral> = sqlx::query_as(&format!("{SELECT_REFERRAL} WHERE id = ?"))
        .bind(referral_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(rel) = rel else {
        bail!("推荐关系不存在");
    };
    if rel.risk_status == "revoked" {
        bail!("这条推荐关系的奖励已经撤销过了");
    }
    let inviter_email: Option<String> =
        sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
            .bind(rel.inviter_id)
            .fetch_optional(&mut *tx)
            .await?;
    let invitee_email: Option<String> =
        sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
            .bind(rel.invitee_id)
            .fetch_optional(&mut *tx)
            .await?;
    let source_ref = format!("referral:{}", rel.id);
    let sub: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT id, starts_at, ends_at FROM subscriptions WHERE tenant_id = ? \
         AND source = 'referral' AND source_ref = ? AND ends_at > ? \
         AND (status = 'active' OR (status = 'suspended' AND suspended_by_admin = 1))",
    )
    .bind(rel.inviter_id)
    .bind(&source_ref)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    let mut recovered_days = 0_i64;
    let mut old_end = None;
    let mut new_end = None;
    if let Some((sub_id, starts_at, ends_at)) = sub {
        let tenant = TenantId(rel.inviter_id);
        old_end = membership::queue_end(&mut tx, tenant, now).await?;
        // 等待前一段订阅结束的天数不属于本次奖励。
        recovered_days = ((ends_at - starts_at.max(now)).max(0) + 86_399) / 86_400;
        sqlx::query(
            "UPDATE subscriptions SET status = 'suspended', cancelled_at = ?, \
             suspended_by_admin = 0, suspended_at = 0, suspend_note = '' WHERE id = ?",
        )
        .bind(now)
        .bind(sub_id)
        .execute(&mut *tx)
        .await?;
        billing::reflow_after_revocation(&mut tx, tenant, now).await?;
        new_end = membership::queue_end(&mut tx, tenant, now).await?;
        sqlx::query(
                "INSERT INTO membership_events \
                 (tenant_id, kind, tier, days, order_no, operator, reason, old_end_at, new_end_at, created_at) \
                 VALUES (?, 'adjust', ?, ?, '', ?, ?, ?, ?, ?)",
            )
            .bind(rel.inviter_id)
            .bind(&rel.reward_tier)
            .bind(-recovered_days)
            .bind(operator)
            .bind(format!("撤销推荐奖励（关系 #{referral_id}）：{note}"))
            .bind(old_end)
            .bind(new_end)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "UPDATE membership_referrals SET reward_status = 'revoked', risk_status = 'revoked', \
         risk_reason = ?, updated_at = ? WHERE id = ?",
    )
    .bind(note)
    .bind(now)
    .bind(referral_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO referral_flags (tenant_id, flagged, reason, updated_at, operator) \
         VALUES (?, 1, ?, ?, ?) \
         ON CONFLICT(tenant_id) DO UPDATE SET flagged = 1, reason = excluded.reason, \
           updated_at = excluded.updated_at, operator = excluded.operator",
    )
    .bind(rel.inviter_id)
    .bind(format!("撤销推荐关系 #{referral_id}：{note}"))
    .bind(now)
    .bind(operator)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let recovery_text = if recovered_days > 0 {
        format!("已收回尚未使用的 {recovered_days} 天，")
    } else if rel.reward_status == "granted" {
        "对应奖励时长已使用完毕，记录保留、不予追回，".to_string()
    } else {
        String::new()
    };
    let inviter_label = inviter_email.as_deref().unwrap_or("未知账号");
    let invitee_label = invitee_email
        .as_deref()
        .map(mask_email)
        .unwrap_or_else(|| format!("用户 #{}", rel.invitee_id));
    let _ = crate::notices::create(
        pool,
        rel.inviter_id,
        "membership",
        &format!("referral:revoke:{}", rel.id),
        "推荐奖励已撤销",
        &format!(
            "与好友 {invitee_label} 的推荐关系（#{referral_id}）奖励已撤销，原因：{note}。{recovery_text}你的账号已被限制参与推荐活动，如有异议可在云端中心「推荐有礼」提交申诉。"
        ),
        now,
    )
    .await;
    audit::record(
        pool,
        Some(TenantId(rel.inviter_id)),
        operator,
        "membership.referral.revoke",
        &format!(
            "推荐关系 #{referral_id}：撤销 {inviter_label} 的奖励（{note}），收回 {recovered_days} 天并限制参与"
        ),
    )
    .await?;
    Ok(json!({
        "ok": true,
        "id": referral_id,
        "revoked_days": recovered_days,
        "old_end_at": old_end,
        "new_end_at": new_end,
        "flagged_tenant_id": rel.inviter_id,
    }))
}

/// 管理员直接限制/解除限制某账号参与推荐活动。
pub async fn admin_flag(
    pool: &SqlitePool,
    operator: &str,
    tenant_id: i64,
    flagged: bool,
    reason: &str,
    now: i64,
) -> Result<()> {
    let reason = reason.trim();
    if flagged && reason.is_empty() {
        bail!("限制账号参与推荐活动必须填写原因");
    }
    if reason.chars().count() > 300 {
        bail!("原因最多 300 字");
    }
    let email: Option<String> = sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
        .bind(tenant_id)
        .fetch_optional(pool)
        .await?;
    let Some(email) = email else {
        bail!("账号不存在");
    };
    if flagged {
        sqlx::query(
            "INSERT INTO referral_flags (tenant_id, flagged, reason, updated_at, operator) \
             VALUES (?, 1, ?, ?, ?) \
             ON CONFLICT(tenant_id) DO UPDATE SET flagged = 1, reason = excluded.reason, \
               updated_at = excluded.updated_at, operator = excluded.operator",
        )
        .bind(tenant_id)
        .bind(reason)
        .bind(now)
        .bind(operator)
        .execute(pool)
        .await?;
        let _ = crate::notices::create(
            pool,
            tenant_id,
            "membership",
            &format!("referral:flag:{tenant_id}:{now}"),
            "推荐活动参与已受限",
            &format!(
                "原因：{reason}。你暂时无法生成新的推荐码，待达成的推荐关系也不会发放奖励；如有异议可在云端中心「推荐有礼」提交申诉。"
            ),
            now,
        )
        .await;
        audit::record(
            pool,
            Some(TenantId(tenant_id)),
            operator,
            "membership.referral.flag",
            &format!("限制 {email} 参与推荐活动：{reason}"),
        )
        .await?;
    } else {
        sqlx::query(
            "UPDATE referral_flags SET flagged = 0, reason = '', appeal_note = '', appealed_at = 0, \
             updated_at = ?, operator = ? WHERE tenant_id = ?",
        )
        .bind(now)
        .bind(operator)
        .bind(tenant_id)
        .execute(pool)
        .await?;
        audit::record(
            pool,
            Some(TenantId(tenant_id)),
            operator,
            "membership.referral.unflag",
            &format!("解除 {email} 的推荐参与限制"),
        )
        .await?;
    }
    Ok(())
}

/// 管理端推荐运营视图：统计、规则与最近关系（含同 IP 复核提示、申诉与风控状态）。
pub async fn admin_overview(pool: &SqlitePool, limit: i64) -> Result<Value> {
    let r = rule(pool).await?;
    let (total, pending, achieved, granted, limit_reached, blocked, revoked): (
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT COUNT(*), \
                COALESCE(SUM(CASE WHEN status = 'pending' THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN status = 'achieved' THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN reward_status = 'granted' THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN reward_status = 'limit_reached' THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN reward_status = 'blocked' THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN reward_status = 'revoked' THEN 1 ELSE 0 END), 0) \
         FROM membership_referrals",
    )
    .fetch_one(pool)
    .await?;
    let total_days: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(CASE WHEN reward_status IN ('granted','revoked') THEN reward_days ELSE 0 END), 0) \
         FROM membership_referrals",
    )
    .fetch_one(pool)
    .await?;
    let rows: Vec<Referral> = sqlx::query_as(&format!(
        "{SELECT_REFERRAL} ORDER BY created_at DESC, id DESC LIMIT ?"
    ))
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;
    let mut relations = Vec::with_capacity(rows.len());
    for rel in rows {
        let inviter: Option<String> = sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
            .bind(rel.inviter_id)
            .fetch_optional(pool)
            .await?;
        let invitee: Option<String> = sqlx::query_scalar("SELECT email FROM tenants WHERE id = ?")
            .bind(rel.invitee_id)
            .fetch_optional(pool)
            .await?;
        // 同 IP 复核提示：该邀请人名下 24 小时内同注册 IP 的关系数
        let same_ip: i64 = if rel.signup_ip.is_empty() {
            0
        } else {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM membership_referrals \
                 WHERE inviter_id = ? AND signup_ip = ? AND created_at >= ? AND created_at < ?",
            )
            .bind(rel.inviter_id)
            .bind(&rel.signup_ip)
            .bind(rel.created_at - 86_400)
            .bind(rel.created_at + 86_400)
            .fetch_one(pool)
            .await?
        };
        relations.push(json!({
            "id": rel.id,
            "inviter_id": rel.inviter_id,
            "inviter": inviter.unwrap_or_default(),
            "invitee_id": rel.invitee_id,
            "invitee": invitee.unwrap_or_default(),
            "status": rel.status,
            "achievement_by": rel.achievement_by,
            "achieved_at": rel.achieved_at,
            "reward_tier": rel.reward_tier,
            "reward_days": rel.reward_days,
            "monthly_limit": rel.monthly_limit,
            "rule_version": rel.rule_version,
            "reward_status": rel.reward_status,
            "reward_start_at": rel.reward_start_at,
            "reward_end_at": rel.reward_end_at,
            "risk_status": rel.risk_status,
            "risk_reason": rel.risk_reason,
            "signup_ip_hint": same_ip >= SAME_IP_HINT_COUNT,
            "same_ip_count": same_ip,
            "created_at": rel.created_at,
        }));
    }
    let flags: Vec<(i64, String, String, i64, i64, String, String)> = sqlx::query_as(
        "SELECT f.tenant_id, COALESCE(t.email, ''), f.reason, f.updated_at, f.appealed_at, \
                f.appeal_note, f.operator FROM referral_flags f \
         LEFT JOIN tenants t ON t.id = f.tenant_id \
         WHERE f.flagged = 1 ORDER BY f.updated_at DESC LIMIT 200",
    )
    .fetch_all(pool)
    .await?;
    let flags_json: Vec<Value> = flags
        .into_iter()
        .map(
            |(tid, email, reason, updated_at, appealed_at, appeal_note, operator)| {
                json!({
                    "tenant_id": tid,
                    "email": email,
                    "reason": reason,
                    "updated_at": updated_at,
                    "appealed_at": appealed_at,
                    "appeal_note": appeal_note,
                    "operator": operator,
                })
            },
        )
        .collect();
    Ok(json!({
        "rule": {
            "version": r.version,
            "tier": r.tier.as_str(),
            "tier_name": r.tier.display_name(),
            "days": r.days,
            "monthly_limit": r.monthly_limit,
            "condition": if r.version=="purchase-v2" {"好友首次付费后发放奖励，退款后复核"} else {"新用户完成注册后，首次成功绑定设备或完成一次云端任务即达成"},
            "same_ip_hint_count": SAME_IP_HINT_COUNT,
        },
        "stats": {
            "total": total,
            "pending": pending,
            "achieved": achieved,
            "granted": granted,
            "limit_reached": limit_reached,
            "blocked": blocked,
            "revoked": revoked,
            "total_reward_days": total_days,
        },
        "relations": relations,
        "flags": flags_json,
    }))
}

/// 事务内查询某账号是否被限制参与推荐（供其它模块复用）。
#[allow(dead_code)]
pub async fn flagged_in(conn: &mut SqliteConnection, tenant: i64) -> Result<bool> {
    let f: Option<i64> =
        sqlx::query_scalar("SELECT flagged FROM referral_flags WHERE tenant_id = ?")
            .bind(tenant)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(f.unwrap_or(0) != 0)
}

/// 当前时间戳便利函数。
pub fn now_ts() -> i64 {
    Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_email_keeps_first_char_and_domain() {
        assert_eq!(mask_email("lin@example.com"), "l***@example.com");
        assert_eq!(mask_email(""), "***");
    }

    #[test]
    fn month_window_is_calendar_month_in_given_timezone() {
        // 2026-12-20 12:00:00 +08:00
        let ts = chrono::NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp();
        let (start, end) = month_window("Asia/Shanghai", ts);
        // 上海时间 12-01 00:00 = UTC 11-30 16:00，距 12-20 12:00 UTC 为 19 天 20 小时
        assert_eq!(start, ts - (19 * 86_400 + 20 * 3600));
        assert_eq!(end - start, 31 * 86_400);
        // 同一时刻在 UTC 下仍是 12 月；跨到纽约时间 12 月 19 日，月份窗口起点不同
        let (ny_start, _ny_end) = month_window("America/New_York", ts);
        assert_ne!(ny_start, start);
        // 非法时区回落上海，不 panic
        let (s, e) = month_window("Not/AZone", ts);
        assert_eq!((s, e), (start, end));
    }
}
