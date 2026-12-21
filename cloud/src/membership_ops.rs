//! 会员运营动作：兑换码、赠送/补偿批次、人工关联待认领流水、退款登记。
//!
//! 所有动作都写 `audit` 与 `membership_events`，并在事务内校验幂等：
//! - 兑换码只存 sha256 摘要，原码只在生成时返回一次；
//! - 赠送批次按 `(batch_key, tenant_id)` 唯一，重跑不重复发放；
//! - 人工关联走与自动匹配相同的结算事务（`billing::grant_subscription`）。

use anyhow::{Result, bail};
use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::billing::{self, GrantSpec, ORDER_COLUMNS, Order};
use crate::membership::Tier;
use crate::models::TenantId;

/// `settings` 里的会员开关。
pub const ENABLED: &str = "membership_enabled";

fn code_hash(code: &str) -> String {
    let normalized: String = code
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    hex::encode(Sha256::digest(normalized.as_bytes()))
}

/// 兑换码批次参数。
pub struct CodeBatch<'a> {
    pub operator: &'a str,
    pub tier: Tier,
    /// 自然月数；>0 时优先
    pub months: i64,
    /// 固定天数
    pub days: i64,
    pub count: u32,
    pub expires_at: i64,
    pub note: &'a str,
}

/// 批次级限制（方案 §3.13）：指定用户、每人最多兑换次数、每人累计天数上限（≤365，可调小）。
pub struct CodeBatchOptions<'a> {
    /// 指定用户邮箱（空 = 不限制）
    pub allowed_email: &'a str,
    /// 每人最多兑换该批次的次数（0 = 不限）
    pub per_user_limit: i64,
    /// 每人经兑换码累计天数上限（1–365）
    pub user_days_cap: i64,
}

impl Default for CodeBatchOptions<'_> {
    fn default() -> Self {
        Self {
            allowed_email: "",
            per_user_limit: 0,
            user_days_cap: 365,
        }
    }
}

/// 生成结果：批次标识与原码（原码只返回这一次）。
pub struct CreatedCodeBatch {
    pub batch_id: i64,
    pub batch_key: String,
    pub allowed_tenant_id: Option<i64>,
    pub codes: Vec<String>,
}

/// 批量生成兑换码（返回原码，只此一次）。`days`/`months` 二选一，`months>0` 用自然月。
/// 兼容旧调用：无指定用户、每人次数不限、累计上限 365 天。
pub async fn create_code_batch(pool: &SqlitePool, spec: CodeBatch<'_>) -> Result<Vec<String>> {
    Ok(
        create_code_batch_with(pool, spec, CodeBatchOptions::default())
            .await?
            .codes,
    )
}

/// 批量生成兑换码并登记批次（方案 §3.13）。
pub async fn create_code_batch_with(
    pool: &SqlitePool,
    spec: CodeBatch<'_>,
    opts: CodeBatchOptions<'_>,
) -> Result<CreatedCodeBatch> {
    let CodeBatch {
        operator,
        tier,
        months,
        days,
        count,
        expires_at,
        note,
    } = spec;
    if !matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) {
        bail!("兑换码只支持付费档");
    }
    if count == 0 || count > 500 {
        bail!("生成数量需在 1–500 之间");
    }
    if months <= 0 && days <= 0 {
        bail!("必须指定时长（月数或天数）");
    }
    if !(0..=50).contains(&opts.per_user_limit) {
        bail!("每人最多兑换次数需在 0–50 之间（0 = 不限）");
    }
    if !(1..=365).contains(&opts.user_days_cap) {
        bail!("每人累计天数上限需在 1–365 天之间（不能超过通用上限 365 天）");
    }
    if months < 0 || days < 0 {
        bail!("时长不能为负");
    }
    let note: String = note.trim().chars().take(200).collect();
    let email = opts.allowed_email.trim().to_lowercase();
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // 指定用户：必须是存在的普通账号
    let allowed_tenant_id: Option<i64> = if email.is_empty() {
        None
    } else {
        let id: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM tenants WHERE lower(email) = ? AND is_admin = 0 AND status = 'active'",
        )
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await?;
        match id {
            Some(id) => Some(id),
            None => bail!("指定用户不存在（或为管理员/已停用账号）"),
        }
    };
    // 生成唯一批次标识：CB + 8 位大写随机字符
    let mut batch_key = String::new();
    for _ in 0..8 {
        let candidate = format!("CB{}", crate::auth::random_token(8).to_uppercase());
        let exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM membership_code_batches WHERE batch_key = ?")
                .bind(&candidate)
                .fetch_one(&mut *tx)
                .await?;
        if exists == 0 {
            batch_key = candidate;
            break;
        }
    }
    if batch_key.is_empty() {
        bail!("批次标识生成失败，请重试");
    }
    let batch_id: i64 = sqlx::query_scalar(
        "INSERT INTO membership_code_batches \
         (batch_key, tier, days, months, total_count, expires_at, note, allowed_tenant_id, allowed_email, \
          per_user_limit, user_days_cap, status, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'active', ?, ?) RETURNING id",
    )
    .bind(&batch_key)
    .bind(tier.as_str())
    .bind(days.max(0))
    .bind(months.max(0))
    .bind(count as i64)
    .bind(expires_at.max(0))
    .bind(&note)
    .bind(allowed_tenant_id)
    .bind(&email)
    .bind(opts.per_user_limit)
    .bind(opts.user_days_cap)
    .bind(operator)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    let mut out = Vec::new();
    for _ in 0..count {
        let raw = crate::auth::random_token(10).to_uppercase();
        let h = code_hash(&raw);
        sqlx::query(
            "INSERT INTO membership_codes \
             (code_hash, batch, batch_id, allowed_tenant_id, tier, days, months, expires_at, status, note, created_by, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'unused', ?, ?, ?)",
        )
        .bind(&h)
        .bind(&batch_key)
        .bind(batch_id)
        .bind(allowed_tenant_id)
        .bind(tier.as_str())
        .bind(days.max(0))
        .bind(months.max(0))
        .bind(expires_at.max(0))
        .bind(&note)
        .bind(operator)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        out.push(raw);
    }
    tx.commit().await?;
    audit::record(
        pool,
        None,
        operator,
        "membership.codes.create",
        &format!(
            "{} {} 个（{} 月 {} 天）批次 {}{}{}",
            tier.as_str(),
            count,
            months,
            days,
            batch_key,
            if allowed_tenant_id.is_some() {
                format!(" 限定 {email}")
            } else {
                String::new()
            },
            if opts.per_user_limit != 0 || opts.user_days_cap != 365 {
                format!(
                    " 每人限兑{}次 累计上限{}天",
                    if opts.per_user_limit == 0 {
                        "不限".to_string()
                    } else {
                        opts.per_user_limit.to_string()
                    },
                    opts.user_days_cap
                )
            } else {
                String::new()
            }
        ),
    )
    .await?;
    Ok(CreatedCodeBatch {
        batch_id,
        batch_key,
        allowed_tenant_id,
        codes: out,
    })
}

/// 停用未兑换的兑换码。已兑换的不受影响。
pub async fn disable_code(
    pool: &SqlitePool,
    operator: &str,
    code_hash_prefix: &str,
) -> Result<u64> {
    let n = sqlx::query(
        "UPDATE membership_codes SET status = 'disabled' WHERE code_hash LIKE ? AND status = 'unused'",
    )
    .bind(format!("{}%", code_hash_prefix.to_ascii_lowercase()))
    .execute(pool)
    .await?
    .rows_affected();
    if n > 0 {
        audit::record(
            pool,
            None,
            operator,
            "membership.codes.disable",
            &format!("停用 {n} 个"),
        )
        .await?;
    }
    Ok(n)
}

/// 停用整个批次（方案 §3.13）：批次置 disabled、未兑换的码置 disabled，已兑换的不受影响。
/// 重复调用幂等（已停用返回 0）。
pub async fn disable_code_batch(
    pool: &SqlitePool,
    operator: &str,
    batch_id: i64,
    note: &str,
) -> Result<u64> {
    let note: String = note.trim().chars().take(200).collect();
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT batch_key, status FROM membership_code_batches WHERE id = ?")
            .bind(batch_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((batch_key, status)) = row else {
        bail!("兑换码批次不存在");
    };
    if status == "disabled" {
        tx.commit().await?;
        return Ok(0);
    }
    sqlx::query(
        "UPDATE membership_code_batches \
         SET status = 'disabled', disabled_at = ?, disabled_by = ?, disabled_note = ? WHERE id = ?",
    )
    .bind(now)
    .bind(operator)
    .bind(&note)
    .bind(batch_id)
    .execute(&mut *tx)
    .await?;
    let n = sqlx::query(
        "UPDATE membership_codes SET status = 'disabled' WHERE batch_id = ? AND status = 'unused'",
    )
    .bind(batch_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    audit::record(
        pool,
        None,
        operator,
        "membership.code_batch.disable",
        &format!(
            "批次 {batch_key} 停用未兑换码 {n} 个{}",
            if note.is_empty() {
                String::new()
            } else {
                format!("：{note}")
            }
        ),
    )
    .await?;
    Ok(n)
}

/// 待生效区间（队列语义，方案 §3.13）：页面分别显示当前套餐到期日与待生效区间。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingPeriod {
    pub tier: String,
    pub tier_name: String,
    pub starts_at: i64,
    pub ends_at: i64,
    pub source: String,
}

/// 兑换码解析后的权益：套餐、时长、当前到期与新的到期时间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedeemPreview {
    pub tier: Tier,
    pub months: i64,
    pub days: i64,
    /// 当前有效订阅的到期时间（没有则 None）
    pub current_end: Option<i64>,
    /// 本次兑换权益开始生效的时间（排队时为当前队列末端）
    pub start_at: i64,
    /// 兑换后新的到期时间
    pub new_end: i64,
    /// 兑换后仍然待生效（`starts_at > now`）的区间列表（含本次兑换段）
    pub pending_periods: Vec<PendingPeriod>,
    /// 同一租户重复提交已用过的码：返回原成功结果（幂等）
    pub already_redeemed: bool,
}

impl RedeemPreview {
    pub fn add_days(&self) -> i64 {
        natural_days_for(
            self.current_end,
            self.days,
            self.months,
            Utc::now().timestamp(),
        )
    }
}

/// 列出待生效区间：现有有效订阅中 `starts_at > now` 的段，按开始时间排序；
/// 传入 `extra` 时把本次即将新增的段一并纳入（仅当它排在当前时间之后）。
async fn queued_periods(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
    extra: Option<(Tier, i64, i64, &str)>,
) -> Result<Vec<PendingPeriod>> {
    let rows: Vec<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT tier, starts_at, ends_at, source FROM subscriptions \
         WHERE tenant_id = ? AND status = 'active' AND ends_at > ? AND starts_at > ? \
         ORDER BY starts_at, id",
    )
    .bind(tenant.0)
    .bind(now)
    .bind(now)
    .fetch_all(&mut *conn)
    .await?;
    let mut out: Vec<PendingPeriod> = rows
        .into_iter()
        .map(|(tier, starts_at, ends_at, source)| {
            let t = Tier::from_plan(&tier).unwrap_or(Tier::Free);
            PendingPeriod {
                tier,
                tier_name: t.display_name().to_string(),
                starts_at,
                ends_at,
                source,
            }
        })
        .collect();
    if let Some((tier, starts_at, ends_at, source)) = extra {
        if starts_at > now {
            out.push(PendingPeriod {
                tier: tier.as_str().to_string(),
                tier_name: tier.display_name().to_string(),
                starts_at,
                ends_at,
                source: source.to_string(),
            });
            out.sort_by_key(|p| p.starts_at);
        }
    }
    Ok(out)
}

/// 本次兑换按自然日估算/记录的时长：`days` 直接用；自然月按实际日历天数（跨月 28–31 天不等）。
fn natural_days_for(current_end: Option<i64>, days: i64, months: i64, now: i64) -> i64 {
    if months > 0 {
        let (start, end) = billing::extend_window(current_end, 0, days.max(0), months, now);
        ((end - start) / 86_400).max(1)
    } else {
        days.max(0)
    }
}

#[derive(sqlx::FromRow)]
struct CodeRow {
    code_id: i64,
    tier_s: String,
    days: i64,
    months: i64,
    expires_at: i64,
    status: String,
    batch_id: i64,
    allowed_tenant_id: Option<i64>,
}

struct BatchRule {
    batch_key: String,
    per_user_limit: i64,
    user_days_cap: i64,
    status: String,
}

async fn load_code(conn: &mut SqliteConnection, h: &str) -> Result<Option<CodeRow>> {
    Ok(sqlx::query_as::<_, CodeRow>(
        "SELECT id AS code_id, tier AS tier_s, days, months, expires_at, status, batch_id, allowed_tenant_id \
         FROM membership_codes WHERE code_hash = ?",
    )
    .bind(h)
    .fetch_optional(&mut *conn)
    .await?)
}

async fn load_batch_rule(conn: &mut SqliteConnection, batch_id: i64) -> Result<Option<BatchRule>> {
    let row: Option<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT batch_key, per_user_limit, user_days_cap, status FROM membership_code_batches WHERE id = ?",
    )
    .bind(batch_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(
        |(batch_key, per_user_limit, user_days_cap, status)| BatchRule {
            batch_key,
            per_user_limit,
            user_days_cap,
            status,
        },
    ))
}

async fn max_active_end(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<Option<i64>> {
    let end: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND status = 'active' AND ends_at > ?",
    )
    .bind(tenant.0)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    Ok(end)
}

/// 校验指定用户、批次状态、批次每人次数、批次每人累计自然日上限与通用 365 天上限（方案 §3.13）。
/// 批次上限只统计本批次的兑换记录；365 天为所有兑换码合计的通用上限。
async fn ensure_redeem_allowed(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    code: &CodeRow,
    now: i64,
    current_end: Option<i64>,
) -> Result<()> {
    if let Some(aid) = code.allowed_tenant_id {
        if aid != tenant.0 {
            bail!("该兑换码仅限指定用户兑换，你的账号不能使用");
        }
    }
    let add_days = natural_days_for(current_end, code.days, code.months, now);
    if code.batch_id > 0 {
        let Some(batch) = load_batch_rule(conn, code.batch_id).await? else {
            bail!("兑换码批次不存在");
        };
        if batch.status != "active" {
            bail!("该兑换码所属批次已停用，请联系发码管理员");
        }
        let used_in_batch: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM membership_code_redemptions r \
             JOIN membership_codes c ON c.id = r.code_id \
             WHERE c.batch_id = ? AND r.tenant_id = ?",
        )
        .bind(code.batch_id)
        .bind(tenant.0)
        .fetch_one(&mut *conn)
        .await?;
        if batch.per_user_limit > 0 && used_in_batch >= batch.per_user_limit {
            bail!(
                "本批次每人最多兑换 {} 次，你已兑换 {} 次",
                batch.per_user_limit,
                used_in_batch
            );
        }
        // 批次上限按本批次单独累计：其它批次已经用掉的天数不占用本批次额度
        let batch_days: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(CASE WHEN r.natural_days > 0 THEN r.natural_days ELSE r.days END), 0) \
             FROM membership_code_redemptions r JOIN membership_codes c ON c.id = r.code_id \
             WHERE c.batch_id = ? AND r.tenant_id = ?",
        )
        .bind(code.batch_id)
        .bind(tenant.0)
        .fetch_one(&mut *conn)
        .await?;
        if batch_days + add_days > batch.user_days_cap {
            let left = (batch.user_days_cap - batch_days).max(0);
            bail!(
                "本批次每人累计时长不能超过 {} 天（批次 {}；已用 {} 天，本次 +{} 天超出；最多还能兑换 {} 天）",
                batch.user_days_cap,
                batch.batch_key,
                batch_days,
                add_days,
                left
            );
        }
    }
    // 通用上限：同一用户经所有兑换码累计自然日不超过 365 天（旧记录没有 natural_days 时回退 days 列）
    let used_days: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(CASE WHEN natural_days > 0 THEN natural_days ELSE days END), 0) \
         FROM membership_code_redemptions WHERE tenant_id = ?",
    )
    .bind(tenant.0)
    .fetch_one(&mut *conn)
    .await?;
    if used_days + add_days > 365 {
        let left = (365 - used_days).max(0);
        bail!(
            "同一用户经兑换码累计时长不能超过 365 天（已用 {used_days} 天，本次 +{add_days} 天超出；最多还能兑换 {left} 天）"
        );
    }
    Ok(())
}

/// 校验兑换码但不消费（方案 §3.13「预览不占用代码」）：与 [`redeem_code`] 共用校验规则。
pub async fn preview_code(
    pool: &SqlitePool,
    tenant: TenantId,
    raw_code: &str,
) -> Result<RedeemPreview> {
    let h = code_hash(raw_code);
    if raw_code.trim().is_empty() {
        bail!("请输入兑换码");
    }
    let now = Utc::now().timestamp();
    let mut conn = pool.acquire().await?;
    let Some(code) = load_code(&mut conn, &h).await? else {
        bail!("兑换码不存在，请检查大小写与连字符");
    };
    let current_end = max_active_end(&mut conn, tenant, now).await?;
    if code.status == "used" {
        let mine: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM membership_code_redemptions WHERE code_id = ? AND tenant_id = ?",
        )
        .bind(code.code_id)
        .bind(tenant.0)
        .fetch_optional(&mut *conn)
        .await?;
        if mine.is_some() {
            let tier = Tier::from_plan(&code.tier_s).unwrap_or(Tier::Free);
            let own: Option<(i64, i64)> = sqlx::query_as(
                "SELECT starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'code' AND source_ref = ?",
            )
            .bind(tenant.0)
            .bind(&h)
            .fetch_optional(&mut *conn)
            .await?;
            let pending_periods = queued_periods(&mut conn, tenant, now, None).await?;
            let (own_start, own_end) = own.unzip();
            return Ok(RedeemPreview {
                tier,
                months: code.months,
                days: code.days,
                current_end,
                start_at: own_start.unwrap_or_else(|| current_end.unwrap_or(now)),
                new_end: own_end.unwrap_or_else(|| current_end.unwrap_or(now)),
                pending_periods,
                already_redeemed: true,
            });
        }
        bail!("这个码刚被别人用掉了，或已被停用；请联系发码管理员核对批次");
    }
    if code.status == "disabled" {
        bail!("兑换码已停用，请联系发码管理员");
    }
    if code.expires_at > 0 && code.expires_at < now {
        bail!("兑换码已过期；批次截止后不能再兑换，请找管理员重新发一个");
    }
    let tier = Tier::from_plan(&code.tier_s).ok_or_else(|| anyhow::anyhow!("兑换码套餐无效"))?;
    ensure_redeem_allowed(&mut conn, tenant, &code, now, current_end).await?;
    let (start_at, new_end) = billing::extend_window(current_end, 0, code.days, code.months, now);
    let pending_periods = queued_periods(
        &mut conn,
        tenant,
        now,
        Some((tier, start_at, new_end, "code")),
    )
    .await?;
    drop(conn);
    Ok(RedeemPreview {
        tier,
        months: code.months,
        days: code.days,
        current_end,
        start_at,
        new_end,
        pending_periods,
        already_redeemed: false,
    })
}

/// 用户兑换：事务内校验未过期、未停用、未被他人使用，并写订阅与流水。
/// 单用户经兑换码累计自然日上限默认 365 天（方案 §3.13），批次可对本批次设更小的每人上限。
pub async fn redeem_code(
    pool: &SqlitePool,
    tenant: TenantId,
    raw_code: &str,
) -> Result<RedeemPreview> {
    let h = code_hash(raw_code);
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(code) = load_code(&mut tx, &h).await? else {
        bail!("兑换码不存在");
    };
    if code.status == "used" {
        // 重试同一请求：返回已成功的结果而不是报错（幂等）
        let red: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM membership_code_redemptions WHERE code_id = ? AND tenant_id = ?",
        )
        .bind(code.code_id)
        .bind(tenant.0)
        .fetch_optional(&mut *tx)
        .await?;
        if red.is_some() {
            let tier = Tier::from_plan(&code.tier_s).unwrap_or(Tier::Free);
            let current_end = max_active_end(&mut tx, tenant, now).await?;
            let own: Option<(i64, i64)> = sqlx::query_as(
                "SELECT starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'code' AND source_ref = ?",
            )
            .bind(tenant.0)
            .bind(&h)
            .fetch_optional(&mut *tx)
            .await?;
            let pending_periods = queued_periods(&mut tx, tenant, now, None).await?;
            let (own_start, own_end) = own.unzip();
            tx.commit().await?;
            return Ok(RedeemPreview {
                tier,
                months: code.months,
                days: code.days,
                current_end,
                start_at: own_start.unwrap_or_else(|| current_end.unwrap_or(now)),
                new_end: own_end.or(current_end).unwrap_or(now),
                pending_periods,
                already_redeemed: true,
            });
        }
        bail!("兑换码已被使用");
    }
    if code.status == "disabled" {
        bail!("兑换码已停用");
    }
    if code.expires_at > 0 && code.expires_at < now {
        bail!("兑换码已过期");
    }
    let tier = Tier::from_plan(&code.tier_s).ok_or_else(|| anyhow::anyhow!("兑换码套餐无效"))?;
    let current_end = max_active_end(&mut tx, tenant, now).await?;
    ensure_redeem_allowed(&mut tx, tenant, &code, now, current_end).await?;
    let (pred_start, pred_end) =
        billing::extend_window(current_end, 0, code.days, code.months, now);
    let pending_periods = queued_periods(
        &mut tx,
        tenant,
        now,
        Some((tier, pred_start, pred_end, "code")),
    )
    .await?;
    // 标记已用（条件更新防并发双花）
    let changed = sqlx::query(
        "UPDATE membership_codes SET status = 'used', used_at = ?, used_by = ? WHERE id = ? AND status = 'unused'",
    )
    .bind(now)
    .bind(tenant.0)
    .bind(code.code_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("兑换码刚刚被用掉了");
    }
    let (start, end) = billing::grant_subscription(
        &mut tx,
        GrantSpec {
            tenant_id: tenant.0,
            tier,
            source: "code",
            source_ref: &h,
            base: 0,
            days: code.days,
            months: code.months,
            now,
        },
    )
    .await?;
    // 入库列语义不变：`days` 沿用旧口径（月数 × 30），`natural_days` 记录实际自然日天数
    let days_col = if code.months > 0 {
        code.months * 30
    } else {
        code.days
    };
    let actual_natural_days = ((end - start) / 86_400).max(1);
    let event_id: i64 = sqlx::query_scalar(
        "INSERT INTO membership_code_redemptions (code_id, tenant_id, days, natural_days, created_at) \
         VALUES (?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(code.code_id)
    .bind(tenant.0)
    .bind(days_col)
    .bind(actual_natural_days)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(tenant),
        "user",
        "membership.code.redeem",
        &format!(
            "{} {} 个月 / {} 天，到 {end}",
            tier.as_str(),
            code.months,
            code.days
        ),
    )
    .await?;
    let _ = event_id;
    Ok(RedeemPreview {
        tier,
        months: code.months,
        days: code.days,
        current_end,
        start_at: start,
        new_end: end,
        pending_periods,
        already_redeemed: false,
    })
}

/// 赠送批次：给一批租户发同一套餐同一时长，按 `(batch_key, tenant_id)` 幂等。
/// 返回（成功数，跳过数）。`batch_key` 为批次唯一标识，如 `launch_gift_2026`。
pub struct GrantBatch<'a> {
    pub operator: &'a str,
    pub batch_key: &'a str,
    pub tier: Tier,
    pub months: i64,
    pub days: i64,
    pub tenant_ids: &'a [i64],
    pub reason: &'a str,
}

pub async fn grant_batch(pool: &SqlitePool, spec: GrantBatch<'_>) -> Result<(usize, usize)> {
    let GrantBatch {
        operator,
        batch_key,
        tier,
        months,
        days,
        tenant_ids,
        reason,
    } = spec;
    if batch_key.trim().is_empty() {
        bail!("缺少批次标识");
    }
    let now = Utc::now().timestamp();
    let mut ok = 0;
    let mut skipped = 0;
    for &tid in tenant_ids {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        // 幂等：同批次同租户已发过就跳过
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM membership_grants WHERE batch_key = ? AND tenant_id = ?",
        )
        .bind(batch_key)
        .bind(tid)
        .fetch_one(&mut *tx)
        .await?;
        if exists > 0 {
            skipped += 1;
            tx.commit().await?;
            continue;
        }
        let res: Result<(i64, i64)> = async {
            let (start, end) = billing::grant_subscription(
                &mut tx,
                GrantSpec {
                    tenant_id: tid,
                    tier,
                    source: "grant",
                    source_ref: &format!("{batch_key}:{tid}"),
                    base: 0,
                    days,
                    months,
                    now,
                },
            )
            .await?;
            sqlx::query(
                "INSERT INTO membership_grants (batch_key, tenant_id, tier, days, months, status, reason, operator, starts_at, ends_at, created_at) \
                 VALUES (?, ?, ?, ?, ?, 'granted', ?, ?, ?, ?, ?)",
            )
            .bind(batch_key)
            .bind(tid)
            .bind(tier.as_str())
            .bind(days.max(0))
            .bind(months.max(0))
            .bind(reason)
            .bind(operator)
            .bind(start)
            .bind(end)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            Ok((start, end))
        }
        .await;
        match res {
            Ok((_, end)) => {
                tx.commit().await?;
                ok += 1;
                if let Err(e) = crate::membership_downgrade::resume_if_covered(
                    pool,
                    crate::models::TenantId(tid),
                    now,
                )
                .await
                {
                    tracing::warn!("赠送后恢复暂停任务失败 tid={tid}: {e:#}");
                }
                // 站内通知：批次发放到账（按到期时间区分批次，重跑不重复）
                let kind = if batch_key.starts_with("register") {
                    "register"
                } else {
                    "launch"
                };
                let title = if kind == "register" {
                    format!("已赠送 {}（{}）", tier.display_name(), tier.subtitle())
                } else {
                    format!("已为你开通 {}（{}）", tier.display_name(), tier.subtitle())
                };
                let body = if kind == "register" {
                    format!(
                        "新用户注册福利：有效期至 {}，到期后按 Free 执行，不自动扣款。",
                        crate::bjtime::fmt_short(end)
                    )
                } else {
                    format!(
                        "{reason} 有效期至 {}，到期后按 Free 执行，不自动扣款。",
                        crate::bjtime::fmt_short(end)
                    )
                };
                let _ = crate::notices::create(
                    pool,
                    tid,
                    "membership",
                    &format!("gift:{batch_key}:{tid}:{end}"),
                    &title,
                    &body,
                    now,
                )
                .await;
            }
            Err(e) => {
                tx.rollback().await.ok();
                tracing::warn!("赠送批次 {batch_key} 租户 {tid} 失败: {e:#}");
                skipped += 1;
            }
        }
    }
    audit::record(
        pool,
        None,
        operator,
        "membership.grants.batch",
        &format!(
            "{batch_key} → {} {} ok={ok} skip={skipped}",
            tier.as_str(),
            if months > 0 {
                format!("{months}月")
            } else {
                format!("{days}天")
            }
        ),
    )
    .await?;
    Ok((ok, skipped))
}

/// 管理员人工关联待认领流水到订单：走与自动匹配相同的结算事务，必须填写原因。
pub async fn link_unmatched(
    pool: &SqlitePool,
    operator: &str,
    unmatched_id: i64,
    order_no: &str,
    note: &str,
) -> Result<()> {
    if note.trim().is_empty() {
        bail!("人工关联必须填写原因");
    }
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<(String, i64, String, String)> = sqlx::query_as(
        "SELECT trade_no, amount_cents, status, reason FROM billing_unmatched_transactions WHERE id = ?",
    )
    .bind(unmatched_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((trade_no, amount_cents, status, _reason)) = row else {
        bail!("待认领流水不存在");
    };
    if status != "pending" {
        bail!("该流水已处理过（{status}）");
    }
    let trans_dt: String =
        sqlx::query_scalar("SELECT trans_dt FROM billing_unmatched_transactions WHERE id = ?")
            .bind(unmatched_id)
            .fetch_one(&mut *tx)
            .await?;
    let paid_at = billing::parse_trans_dt(&trans_dt).unwrap_or(now);
    let order: Option<Order> = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE order_no = ?"
    ))
    .bind(order_no)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(order) = order else {
        bail!("目标订单不存在");
    };
    if order.pay_cents != amount_cents {
        bail!(
            "流水金额与订单应付金额不一致（{} ≠ {}），不能关联",
            amount_cents,
            order.pay_cents
        );
    }
    // 状态白名单（P3-5）：只允许未支付/过期/取消订单人工关联，已付、部分付款、已退款一律拒绝
    match order.status.as_str() {
        "pending" | "expired" | "cancelled" => {}
        "paid" => bail!("订单已支付，无需关联"),
        "partial" => {
            bail!("该订单为部分付款（partial），请使用「人工补齐」或先关闭部分付款订单");
        }
        "refunded" | "closed_refund_due" => bail!("订单已退款或已关闭待退款，不能再关联补单"),
        other => bail!("当前订单状态（{other}）不能关联"),
    }
    let updated = sqlx::query(
        "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ?, \
         paid_cents = pay_cents, overpay_cents = 0, topup_cents = 0, \
         topup_issued_at = NULL, topup_expires_at = NULL, partial_deadline = NULL, \
         first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
         WHERE order_no = ? AND status IN ('pending','expired','cancelled')",
    )
    .bind(paid_at)
    .bind(&trade_no)
    .bind(order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated != 1 {
        bail!("订单状态更新失败");
    }
    billing::grant_order_purchase(&mut tx, &order, paid_at, now).await?;
    let updated_events = sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND trade_no = ? AND outcome IN ('unmatched','claimed')",
    )
    .bind(order_no)
    .bind(&order.channel)
    .bind(&trade_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated_events == 0 {
        sqlx::query(
            "INSERT OR IGNORE INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, order_no, created_at) \
             VALUES (?, ?, ?, ?, 'matched', ?, ?)",
        )
        .bind(&order.channel)
        .bind(&trade_no)
        .bind(amount_cents)
        .bind(&trans_dt)
        .bind(order_no)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE billing_unmatched_transactions SET status = 'linked', linked_order_no = ?, \
         note = ?, resolved_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(order_no)
    .bind(note)
    .bind(operator)
    .bind(now)
    .bind(unmatched_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(order.tenant_id)),
        operator,
        "billing.unmatched.link",
        &format!("流水 {trade_no} → 订单 {order_no}：{note}"),
    )
    .await?;
    if let Err(e) = crate::membership_notify::order_paid(pool, order_no).await {
        tracing::warn!("写入补单到账通知失败 {order_no}: {e:#}");
    }
    if let Err(e) =
        crate::membership_downgrade::resume_if_covered(pool, TenantId(order.tenant_id), now).await
    {
        tracing::warn!("补单后恢复暂停任务失败 {order_no}: {e:#}");
    }
    Ok(())
}

/// 管理员关联待认领流水时直接补开一张已支付订单（方案 §6.3）：
/// 按流水金额给指定用户新建订单（套餐/周期由管理员选，金额必须与流水完全一致），
/// 同事务内置为 `paid` 并走统一权益结算与审计；流水改记已关联。
/// 幂等：同一流水已被处理直接拒绝；订单号由服务端生成。
pub async fn reopen_unmatched_order(
    pool: &SqlitePool,
    operator: &str,
    unmatched_id: i64,
    tenant_id: i64,
    tier: Tier,
    months: i64,
    note: &str,
) -> Result<String> {
    if note.trim().is_empty() {
        bail!("补开订单必须填写原因");
    }
    if !matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) {
        bail!("该套餐不支持补开订单");
    }
    if !matches!(months, 1 | 3 | 6 | 12) {
        bail!("不支持的购买周期");
    }
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<(String, i64, String, String)> = sqlx::query_as(
        "SELECT trade_no, amount_cents, status, trans_dt FROM billing_unmatched_transactions WHERE id = ?",
    )
    .bind(unmatched_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((trade_no, amount_cents, status, trans_dt)) = row else {
        bail!("待认领流水不存在");
    };
    if status != "pending" {
        bail!("该流水已处理过（{status}）");
    }
    let paid_at = billing::parse_trans_dt(&trans_dt).unwrap_or(now);
    // 目标用户必须是普通账号（管理员不参与购买/补偿）
    let who: Option<(String,)> =
        sqlx::query_as("SELECT email FROM tenants WHERE id = ? AND is_admin = 0")
            .bind(tenant_id)
            .fetch_optional(&mut *tx)
            .await?;
    if who.is_none() {
        bail!("目标用户不存在（或为管理员）");
    }
    // 金额校验：流水金额必须能对上所选套餐周期的牌价（含 0–99 分的唯一偏移）。
    // 首购资格未用掉时，1 个月也可能按首购特价 + 偏移付款；否则按常规价 + 偏移。
    let Some(regular) = billing::period_price_cents(tier, months) else {
        bail!("该套餐不支持这个周期");
    };
    let first_used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND price_kind = 'first' AND first_purchase = 1",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;
    let first = if first_used == 0 && months == 1 {
        billing::first_purchase_cents(tier)
    } else {
        None
    };
    let fits = |base: i64| amount_cents >= base && amount_cents <= base + 99;
    let (list, price_kind) = if first.is_some_and(fits) {
        (first.unwrap(), "first")
    } else if fits(regular) {
        (regular, "regular")
    } else {
        bail!(
            "流水金额与所选套餐周期不符（流水 {} 分，{} {} 个月牌价 {} 分），不能补开",
            amount_cents,
            tier.as_str(),
            months,
            regular
        );
    };
    let order_no = billing::reopen_order_no();
    sqlx::query(
        "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, \
         pay_cents, price_kind, first_purchase, status, idem_key, created_at, expires_at, price_version, \
         paid_cents, paid_at, pay_trade_no) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'paid', ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&order_no)
    .bind(tenant_id)
    .bind(tier.as_str())
    .bind(months)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(list)
    .bind(amount_cents)
    .bind(price_kind)
    .bind(i64::from(price_kind == "first"))
    .bind(format!("reopen:{unmatched_id}"))
    .bind(paid_at)
    .bind(paid_at + billing::ORDER_TTL_SECS)
    .bind(billing::PRICE_VERSION)
    .bind(amount_cents)
    .bind(paid_at)
    .bind(&trade_no)
    .execute(&mut *tx)
    .await?;
    let order: Order = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE order_no = ?"
    ))
    .bind(&order_no)
    .fetch_one(&mut *tx)
    .await?;
    billing::grant_order_purchase(&mut tx, &order, paid_at, now).await?;
    let updated_events = sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND trade_no = ? AND outcome IN ('unmatched','claimed')",
    )
    .bind(&order_no)
    .bind(&order.channel)
    .bind(&trade_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated_events == 0 {
        sqlx::query(
            "INSERT OR IGNORE INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, order_no, created_at) \
             VALUES (?, ?, ?, ?, 'matched', ?, ?)",
        )
        .bind(&order.channel)
        .bind(&trade_no)
        .bind(amount_cents)
        .bind(&trans_dt)
        .bind(&order_no)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE billing_unmatched_transactions SET status = 'linked', linked_order_no = ?, \
         note = ?, resolved_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&order_no)
    .bind(note)
    .bind(operator)
    .bind(now)
    .bind(unmatched_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(tenant_id)),
        operator,
        "billing.unmatched.reopen",
        &format!(
            "流水 {trade_no} 补开订单 {order_no}（{} {} 个月，实付 {amount_cents} 分）：{note}",
            tier.as_str(),
            months
        ),
    )
    .await?;
    if let Err(e) = crate::membership_notify::order_paid(pool, &order_no).await {
        tracing::warn!("写入补开到账通知失败 {order_no}: {e:#}");
    }
    if let Err(e) =
        crate::membership_downgrade::resume_if_covered(pool, TenantId(tenant_id), now).await
    {
        tracing::warn!("补开订单后恢复暂停任务失败 {order_no}: {e:#}");
    }
    Ok(order_no)
}

/// 用户付款申诉经管理员核对后补结算一笔订单（没有对应的待认领流水可关联时）。
///
/// 与 [`link_unmatched`] 走同一套权益结算：订单置 paid、写支付事件、发放订阅、记审计与到账通知。
/// P0-5：必须提供可在支付事件/账务明细中核对的支付宝交易号，且该交易号不能已被其他订单或
/// 未匹配流水占用；空交易号一律拒绝，防止无凭证直接补单。
/// 幂等：订单已是 paid / refunded 直接拒绝；同订单只会结算一次（`subscriptions` 唯一约束兜底）。
pub async fn settle_appeal_order(
    pool: &SqlitePool,
    operator: &str,
    order_no: &str,
    trade_no: &str,
    note: &str,
) -> Result<()> {
    if note.trim().is_empty() {
        bail!("补单必须填写原因");
    }
    let trade_no = trade_no.trim();
    if trade_no.is_empty() {
        bail!("补单必须提供已核对到账的支付宝交易号");
    }
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order: Option<Order> = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE order_no = ?"
    ))
    .bind(order_no)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(order) = order else {
        bail!("目标订单不存在");
    };
    if order.status == "paid" {
        bail!("订单已支付，无需补单");
    }
    if order.status == "refunded" {
        bail!("订单已退款，不能再补单");
    }
    if order.status == "partial" {
        bail!("该订单为部分付款（partial），请使用「人工补齐」结算");
    }
    // 交易号核对（P3-5）：必须真实存在于待认领流水或支付事件，且金额与订单应付一致；
    // 不能与已有订单、其他结算事件冲突。空交易号或伪造交易号一律拒绝。
    let used_order: Option<(String,)> = sqlx::query_as(
        "SELECT order_no FROM billing_orders WHERE pay_trade_no = ? AND order_no <> ?",
    )
    .bind(trade_no)
    .bind(order_no)
    .fetch_optional(&mut *tx)
    .await?;
    if used_order.is_some() {
        bail!("该交易号已关联其他订单，不能重复使用");
    }
    let unmatched: Option<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT id, amount_cents, trans_dt, status FROM billing_unmatched_transactions \
         WHERE channel = ? AND trade_no = ?",
    )
    .bind(&order.channel)
    .bind(trade_no)
    .fetch_optional(&mut *tx)
    .await?;
    let mut unmatched_id: Option<i64> = None;
    let mut paid_at: Option<i64> = None;
    if let Some((id, amount, trans_dt, status)) = &unmatched {
        if status != "pending" {
            bail!("该交易号已处理（{status}），不能用于补单");
        }
        if *amount != order.pay_cents {
            bail!(
                "交易号金额（{} 分）与订单应付金额（{} 分）不一致，不能补单",
                amount,
                order.pay_cents
            );
        }
        unmatched_id = Some(*id);
        paid_at = billing::parse_trans_dt(trans_dt);
    }
    let seen: Option<(i64, String, String, String)> = sqlx::query_as(
        "SELECT amount_cents, paid_at, outcome, order_no FROM payment_events \
         WHERE channel = ? AND trade_no = ?",
    )
    .bind(&order.channel)
    .bind(trade_no)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((amount, ev_paid_at, outcome, ev_order)) = &seen {
        if outcome == "matched" && ev_order != order_no {
            bail!("该交易号已用于其他订单结算");
        }
        if outcome == "claimed" {
            bail!("该交易号已在其他订单的认领/补差流程中");
        }
        if *amount != order.pay_cents {
            bail!(
                "交易号金额（{} 分）与订单应付金额（{} 分）不一致，不能补单",
                amount,
                order.pay_cents
            );
        }
        if paid_at.is_none() {
            paid_at = billing::parse_trans_dt(ev_paid_at);
        }
    }
    if unmatched.is_none() && seen.is_none() {
        bail!("该交易号不在账务明细/待认领记录中，请先在待认领列表核对后关联");
    }
    let paid_at = paid_at.unwrap_or(now);
    let updated = sqlx::query(
        "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ?, \
         paid_cents = pay_cents, overpay_cents = 0, topup_cents = 0, \
         topup_issued_at = NULL, topup_expires_at = NULL, partial_deadline = NULL, \
         first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
         WHERE order_no = ? AND status NOT IN ('paid','refunded','closed_refund_due')",
    )
    .bind(paid_at)
    .bind(trade_no)
    .bind(order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated != 1 {
        bail!("订单状态更新失败");
    }
    billing::grant_order_purchase(&mut tx, &order, paid_at, now).await?;
    let updated_events = sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND trade_no = ? AND outcome IN ('unmatched','claimed')",
    )
    .bind(order_no)
    .bind(&order.channel)
    .bind(trade_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated_events == 0 {
        sqlx::query(
            "INSERT OR IGNORE INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, order_no, created_at) \
             VALUES (?, ?, ?, ?, 'matched', ?, ?)",
        )
        .bind(&order.channel)
        .bind(trade_no)
        .bind(order.pay_cents)
        .bind(paid_at.to_string())
        .bind(order_no)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(uid) = unmatched_id {
        sqlx::query(
            "UPDATE billing_unmatched_transactions SET status = 'linked', linked_order_no = ?, \
             note = ?, resolved_by = ?, updated_at = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(order_no)
        .bind(format!("申诉补单：{note}"))
        .bind(operator)
        .bind(now)
        .bind(uid)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(order.tenant_id)),
        operator,
        "billing.appeal.settle",
        &format!("申诉补单 {order_no}（交易号 {trade_no}）：{note}"),
    )
    .await?;
    if let Err(e) = crate::membership_notify::order_paid(pool, order_no).await {
        tracing::warn!("写入补单到账通知失败 {order_no}: {e:#}");
    }
    if let Err(e) =
        crate::membership_downgrade::resume_if_covered(pool, TenantId(order.tenant_id), now).await
    {
        tracing::warn!("补单后恢复暂停任务失败 {order_no}: {e:#}");
    }
    Ok(())
}

/// 忽略一条待认领流水（写原因）。
pub async fn ignore_unmatched(
    pool: &SqlitePool,
    operator: &str,
    unmatched_id: i64,
    note: &str,
) -> Result<()> {
    if note.trim().is_empty() {
        bail!("忽略流水必须填写原因");
    }
    let now = Utc::now().timestamp();
    let n = sqlx::query(
        "UPDATE billing_unmatched_transactions SET status = 'ignored', note = ?, updated_at = ? WHERE id = ? AND status = 'pending'",
    )
    .bind(note)
    .bind(now)
    .bind(unmatched_id)
    .execute(pool)
    .await?
    .rows_affected();
    if n == 0 {
        bail!("流水不存在或已处理");
    }
    audit::record(
        pool,
        None,
        operator,
        "billing.unmatched.ignore",
        &format!("流水 #{unmatched_id}：{note}"),
    )
    .await?;
    Ok(())
}

/// 登记一笔人工退款（首版无 API 原路退款，管理员线下转账后登记）。
/// 订单状态标记 refunded；同订单只允许登记一次（防重复记账）；首购资格不恢复。
pub async fn record_refund(
    pool: &SqlitePool,
    operator: &str,
    order_no: &str,
    amount_cents: i64,
    channel_refund_no: &str,
    note: &str,
) -> Result<String> {
    if amount_cents <= 0 {
        bail!("退款金额必须大于 0");
    }
    let now = Utc::now().timestamp();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order: Option<Order> = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE order_no = ?"
    ))
    .bind(order_no)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(order) = order else {
        bail!("订单不存在");
    };
    if order.status != "paid" {
        bail!("只有已支付订单可以登记退款");
    }
    let refundable = billing::refundable_cents(&order);
    if amount_cents > refundable {
        bail!("退款金额不能超过实付金额（{} 分）", refundable);
    }
    // 7 天窗口：超过 7 天的退款要管理员特批，这里仍允许但记录原因（方案 §6.5）
    let refund_no = format!("RF{}", crate::auth::random_token(8).to_uppercase());
    sqlx::query(
        "INSERT INTO billing_refunds \
         (refund_no, order_no, tenant_id, amount_cents, channel_refund_no, status, note, operator, \
          created_at, source, trade_no, resolved_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, 'done', ?, ?, ?, 'manual', ?, ?, ?)",
    )
    .bind(&refund_no)
    .bind(order_no)
    .bind(order.tenant_id)
    .bind(amount_cents)
    .bind(channel_refund_no)
    .bind(note)
    .bind(operator)
    .bind(now)
    .bind(&order.pay_trade_no)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE billing_orders SET status = 'refunded', closed_at = ?, close_reason = 'refund', \
         topup_cents = 0, topup_issued_at = NULL, topup_expires_at = NULL, partial_deadline = NULL \
         WHERE order_no = ?",
    )
    .bind(now)
    .bind(order_no)
    .execute(&mut *tx)
    .await?;
    // 统一权益策略（P3-5）：退款即撤销该订单发放的权益，并按尾部扣减重算叠加订阅
    let revoked_secs = billing::revoke_order_entitlement(&mut tx, &order, now).await?;
    sqlx::query(
        "INSERT INTO membership_events (tenant_id, kind, tier, days, order_no, operator, reason, new_end_at, created_at) \
         VALUES (?, 'refund', ?, 0, ?, ?, ?, NULL, ?)",
    )
    .bind(order.tenant_id)
    .bind(&order.tier)
    .bind(order_no)
    .bind(operator)
    .bind(format!(
        "退款 {amount_cents} 分（撤销 {} 秒权益）：{note}",
        revoked_secs
    ))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(order.tenant_id)),
        operator,
        "billing.refund",
        &format!("订单 {order_no} 退 {amount_cents} 分（{note}）"),
    )
    .await?;
    let _ = crate::notices::create(
        pool,
        order.tenant_id,
        "billing",
        &format!("refund:{refund_no}"),
        "退款已登记",
        &format!(
            "订单 {order_no} 的退款 {} 元已登记（退款单 {refund_no}），款项按线下转账退回。",
            format_cents(amount_cents)
        ),
        now,
    )
    .await;
    Ok(refund_no)
}

/// 金额（分）格式化为「12.34」。
pub(crate) fn format_cents(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, (cents % 100).abs())
}

/// 启动时补种子（测试里直接调）。
pub async fn enabled(pool: &SqlitePool) -> Result<bool> {
    Ok(crate::settings::get(pool, ENABLED).await?.as_deref() == Some("1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_hash_normalizes_case_and_dashes() {
        assert_eq!(code_hash("ab-cd"), code_hash("ABCD"));
        assert_eq!(code_hash(" ab cd "), code_hash("ABCD"));
        assert_ne!(code_hash("ABCD"), code_hash("ABCE"));
        assert_eq!(code_hash("abcd").len(), 64);
    }
}
