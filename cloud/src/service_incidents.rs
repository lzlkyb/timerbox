//! 系统故障事件与补偿管理（方案 §3.12）。
//!
//! 流程：
//! 1. 创建故障事件（标题、影响范围、起止时间、根因、恢复说明、负责人、公开说明）；
//! 2. 按设备 / 任务 / 执行记录生成受影响用户候选名单（预览，不落库；支持手动追加账号）；
//! 3. 选择补偿档位与时长、填公开说明与内部原因，生成唯一补偿批次（`incident:{event}:{scope}:{seq}`）；
//! 4. 按租户与批次幂等发放（复用 `membership_grants` 唯一约束 + `subscriptions(source='compensation')`），
//!    部分失败保留失败原因，只重试失败项；
//! 5. 成功发放的用户收到站内通知（故障时间、补偿时长、起止时间、会员权益与到期后规则）；
//! 6. 管理端查看成功/失败/已通知/未读统计、导出结果（CSV）。
//!
//! 附加：
//! - 单用户手工补偿（`manual_compensate`）：必须填原因并关联故障事件或客服工单；不生成现金订单、
//!   不自动续费、不影响首购资格；
//! - 高金额/大范围批次（总时长 >= 30 天或人数 > 50）必须带 `confirm=true` 二次确认才执行，
//!   名单摘要（人数 + 哈希）写入批次与审计；
//! - 补偿优先沿用受影响用户当时的档位：候选名单按受影响套餐分组给出建议补偿档位
//!   （Max 故障补偿 Max；免费/已过期补偿 Starter），管理员可在批次上覆盖。

use anyhow::{Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::billing::{self, GrantSpec};
use crate::membership::Tier;
use crate::models::TenantId;

/// 建议处理区间（方案 §3.12 表格，仅作提示）。
pub const SINGLE_HINT: &str = "单个用户凭据/设备/任务异常：修复后按实际影响赠送 1～3 天";
pub const REGIONAL_HINT: &str = "区域性/部分用户云端不可用：批量赠送 3～7 天 Starter";
pub const GLOBAL_HINT: &str = "大面积不可用或核心任务长期中断：批量赠送 7～30 天原套餐等值会员";
pub const SEVERE_HINT: &str =
    "数据丢失、重复执行造成明显损失：单独建立补偿方案（可叠加时长/专属处理/退款）";

/// 大范围/高金额批次二次确认阈值（人）。
pub const CONFIRM_RECIPIENT_THRESHOLD: i64 = 50;
/// 单批人数上限。
pub const MAX_RECIPIENTS: i64 = 2000;
/// 补偿天数上限与月数上限。
pub const MAX_DAYS: i64 = 90;
pub const MAX_MONTHS: i64 = 12;

pub const SCOPES: [&str; 4] = ["single", "regional", "global", "severe"];

/// 故障事件行。
#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct Incident {
    pub id: i64,
    pub title: String,
    pub scope: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub root_cause: String,
    pub recovery_note: String,
    pub owner: String,
    pub public_note: String,
    pub internal_note: String,
    pub status: String,
    pub policy: String,
    pub created_by: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 补偿批次行。
#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct Batch {
    pub id: i64,
    pub incident_id: i64,
    pub batch_key: String,
    pub tier: String,
    pub days: i64,
    pub months: i64,
    pub scope: String,
    pub public_note: String,
    pub reason: String,
    pub summary: String,
    pub policy_version: String,
    pub status: String,
    pub created_by: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 名单候选用户。
#[derive(Debug, Clone, serde::Serialize)]
pub struct Candidate {
    pub tenant_id: i64,
    pub email: String,
    /// 受影响时（或当前）的有效档位
    pub tier: String,
    /// 建议补偿档位（付费档原档；免费/历史档给 Starter）
    pub suggested_tier: String,
    /// 受影响依据：failed_jobs / runs / devices / manual / all_active
    pub basis: String,
    pub evidence: i64,
}

fn hint_for(scope: &str) -> &'static str {
    match scope {
        "single" => SINGLE_HINT,
        "global" => GLOBAL_HINT,
        "severe" => SEVERE_HINT,
        _ => REGIONAL_HINT,
    }
}

/// 补偿档位规范化：付费档原样；Free/历史档 → Starter。
pub fn suggested_tier(tier: &str) -> Tier {
    match Tier::from_plan(tier) {
        Some(Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) => Tier::from_plan(tier).unwrap(),
        _ => Tier::Starter,
    }
}

fn clean(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn fmt_time(ts: i64) -> String {
    crate::bjtime::fmt_short(ts)
}

fn tier_label(tier: Tier) -> String {
    format!("{}（{}）", tier.display_name(), tier.subtitle())
}

fn duration_text(months: i64, days: i64) -> String {
    if months > 0 {
        format!("{months} 个月")
    } else {
        format!("{days} 天")
    }
}

/// 校验并规范化补偿档位与时长（不接受 Free / 历史档，时长二选一）。
pub fn normalize_grant(tier_raw: &str, days: i64, months: i64) -> Result<(Tier, i64, i64)> {
    let Some(tier) = Tier::from_plan(tier_raw.trim()) else {
        bail!("补偿套餐不存在");
    };
    if !matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) {
        bail!("补偿只支持付费档（Starter / Plus / Pro / Max）");
    }
    if months > 0 && days > 0 {
        bail!("时长只能选月数或天数其中一种");
    }
    if months > MAX_MONTHS {
        bail!("补偿月数不能超过 {MAX_MONTHS} 个月");
    }
    if days > MAX_DAYS {
        bail!("补偿天数不能超过 {MAX_DAYS} 天");
    }
    if months <= 0 && days <= 0 {
        bail!("必须指定补偿时长（月数或天数）");
    }
    if months < 0 || days < 0 {
        bail!("补偿时长不能为负");
    }
    Ok((tier, days, months))
}

/// 名单摘要：人数 + 排序后租户 id 的 sha256 前 16 位。
pub fn list_summary(tenant_ids: &[i64]) -> String {
    let mut ids: Vec<i64> = tenant_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let joined = ids
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let digest = hex::encode(Sha256::digest(joined.as_bytes()));
    format!("{} 人 · 名单摘要 {}", ids.len(), &digest[..16])
}

// ---------------------------------------------------------------------------
// 事件
// ---------------------------------------------------------------------------

/// 创建故障事件。
#[allow(clippy::too_many_arguments)]
pub async fn create_incident(
    pool: &SqlitePool,
    operator: &str,
    title: &str,
    scope: &str,
    started_at: i64,
    ended_at: i64,
    root_cause: &str,
    recovery_note: &str,
    owner: &str,
    public_note: &str,
    internal_note: &str,
    now: i64,
) -> Result<i64> {
    let title = clean(title, 120);
    if title.is_empty() {
        bail!("故障事件标题必填");
    }
    let scope = scope.trim();
    if !SCOPES.contains(&scope) {
        bail!("影响范围只能是 single / regional / global / severe");
    }
    if started_at <= 0 {
        bail!("故障开始时间必填");
    }
    if ended_at > 0 && ended_at < started_at {
        bail!("恢复时间不能早于开始时间");
    }
    if now > 0 && started_at > now + 600 {
        bail!("故障开始时间不能晚于当前时间");
    }
    let status = if ended_at > 0 { "resolved" } else { "open" };
    let root_cause = clean(root_cause, 500);
    let recovery_note = clean(recovery_note, 500);
    let owner = clean(owner, 80);
    let public_note = clean(public_note, 500);
    let internal_note = clean(internal_note, 500);
    let policy = format!("{scope}：{}", hint_for(scope));
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO service_incidents \
         (title, scope, started_at, ended_at, root_cause, recovery_note, owner, public_note, \
          internal_note, status, policy, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(&title)
    .bind(scope)
    .bind(started_at)
    .bind(ended_at.max(0))
    .bind(&root_cause)
    .bind(&recovery_note)
    .bind(&owner)
    .bind(&public_note)
    .bind(&internal_note)
    .bind(status)
    .bind(&policy)
    .bind(operator)
    .bind(now)
    .bind(now)
    .fetch_one(pool)
    .await?;
    audit::record(
        pool,
        None,
        operator,
        "service.incident.create",
        &format!(
            "故障事件 #{id} {title}（{scope}，{}）",
            fmt_time(started_at)
        ),
    )
    .await?;
    Ok(id)
}

/// 更新故障事件：恢复时间、状态、根因/恢复说明/负责人/备注。恢复时自动把状态推进到 resolved。
#[allow(clippy::too_many_arguments)]
pub async fn update_incident(
    pool: &SqlitePool,
    operator: &str,
    id: i64,
    ended_at: Option<i64>,
    status: Option<&str>,
    root_cause: Option<&str>,
    recovery_note: Option<&str>,
    owner: Option<&str>,
    public_note: Option<&str>,
    internal_note: Option<&str>,
    now: i64,
) -> Result<Value> {
    let cur: Option<Incident> =
        sqlx::query_as::<_, Incident>("SELECT * FROM service_incidents WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let Some(cur) = cur else {
        bail!("故障事件不存在");
    };
    let new_ended = ended_at.unwrap_or(cur.ended_at);
    if new_ended > 0 && new_ended < cur.started_at {
        bail!("恢复时间不能早于开始时间");
    }
    let new_status = match status.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            if !matches!(s, "open" | "resolved" | "closed") {
                bail!("事件状态只能是 open / resolved / closed");
            }
            if s == "resolved" && new_ended == 0 {
                bail!("标记已恢复前请填写恢复时间");
            }
            s
        }
        None => {
            if cur.ended_at == 0 && new_ended > 0 {
                "resolved"
            } else {
                cur.status.as_str()
            }
        }
    };
    if new_status == "resolved" && new_ended == 0 {
        bail!("标记已恢复前请填写恢复时间");
    }
    let new_root = root_cause.map(|s| clean(s, 500)).unwrap_or(cur.root_cause);
    let new_recovery = recovery_note
        .map(|s| clean(s, 500))
        .unwrap_or(cur.recovery_note);
    let new_owner = owner.map(|s| clean(s, 80)).unwrap_or(cur.owner);
    let new_public = public_note
        .map(|s| clean(s, 500))
        .unwrap_or(cur.public_note);
    let new_internal = internal_note
        .map(|s| clean(s, 500))
        .unwrap_or(cur.internal_note);
    sqlx::query(
        "UPDATE service_incidents SET ended_at = ?, status = ?, root_cause = ?, recovery_note = ?, \
         owner = ?, public_note = ?, internal_note = ?, updated_at = ? WHERE id = ?",
    )
    .bind(new_ended)
    .bind(new_status)
    .bind(&new_root)
    .bind(&new_recovery)
    .bind(&new_owner)
    .bind(&new_public)
    .bind(&new_internal)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    audit::record(
        pool,
        None,
        operator,
        "service.incident.update",
        &format!(
            "故障事件 #{id} → {new_status}，恢复时间 {}",
            fmt_time(new_ended)
        ),
    )
    .await?;
    Ok(json!({"ok": true, "id": id, "status": new_status, "ended_at": new_ended}))
}

/// 事件与批次概览（管理端补偿管理页）。
pub async fn overview(pool: &SqlitePool, limit: i64) -> Result<Value> {
    let limit = limit.clamp(1, 200);
    let incidents: Vec<Incident> = sqlx::query_as::<_, Incident>(
        "SELECT * FROM service_incidents ORDER BY started_at DESC, id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let batches: Vec<Batch> = sqlx::query_as::<_, Batch>(
        "SELECT * FROM service_incident_batches ORDER BY id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut incident_json = Vec::with_capacity(incidents.len());
    for i in &incidents {
        let mut v = serde_json::to_value(i)?;
        let batch_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM service_incident_batches WHERE incident_id = ?",
        )
        .bind(i.id)
        .fetch_one(pool)
        .await?;
        v["hint"] = json!(hint_for(&i.scope));
        v["batch_count"] = json!(batch_count);
        incident_json.push(v);
    }
    let mut batch_json = Vec::with_capacity(batches.len());
    for b in &batches {
        let stats = batch_stats(pool, b.id).await?;
        let mut v = serde_json::to_value(b)?;
        v["stats"] = stats;
        batch_json.push(v);
    }
    Ok(json!({
        "incidents": incident_json,
        "batches": batch_json,
        "scopes": [
            {"id": "single", "label": "单用户异常", "hint": SINGLE_HINT},
            {"id": "regional", "label": "区域性 / 部分用户不可用", "hint": REGIONAL_HINT},
            {"id": "global", "label": "大面积不可用 / 核心任务中断", "hint": GLOBAL_HINT},
            {"id": "severe", "label": "严重事件（单独方案）", "hint": SEVERE_HINT},
        ],
    }))
}

// ---------------------------------------------------------------------------
// 受影响用户候选名单（预览，不落库）
// ---------------------------------------------------------------------------

/// 生成受影响用户候选名单。
///
/// 依据（任一命中即入选，并记录 `basis` 与条数 `evidence`）：
/// - `failed_jobs`：时间段内 `cloud_jobs` 里 `failed` / `needs_auth` / `uncertain` 的作业所属租户；
/// - `runs`：时间段内 `runs` 里有失败/需授权/待核实/跳过以外「失败类」运行记录的租户
///   （`outcome IN ('failed','needs_auth','uncertain')`）；
/// - `devices`：时间段内有设备心跳/配对活动（`devices.last_seen_at` 或 `paired_at` 落在区间）的租户；
/// - 时间段与事件起止取交集：`[started_at - pad, (ended_at>0 ? ended_at : now)]`，
///   其中 `pad` 只对 `devices` 生效（设备最后在线在故障前 24h 内也可能是受影响用户）。
///
/// 过滤：只保留普通、正常、非测试邮箱账号（管理员、测试账号、封禁账号不参与自动名单，可手动追加）。
/// 返回按受影响时的有效档位分组（`suggested_tier` 为建议补偿档位）。
pub async fn preview_candidates(
    pool: &SqlitePool,
    started_at: i64,
    ended_at: i64,
    include: &[String],
    extra_tenant_ids: &[i64],
    now: i64,
) -> Result<Value> {
    if started_at <= 0 {
        bail!("请先填写故障开始时间");
    }
    let end = if ended_at > 0 { ended_at } else { now };
    if end < started_at {
        bail!("故障恢复时间不能早于开始时间");
    }
    let include_set: Vec<&str> = if include.is_empty() {
        vec!["failed_jobs", "runs", "devices"]
    } else {
        include.iter().map(String::as_str).collect()
    };
    let want = |k: &str| include_set.contains(&k);
    // tenant -> (basis set, evidence)
    let mut hits: std::collections::BTreeMap<i64, (std::collections::BTreeSet<String>, i64)> =
        std::collections::BTreeMap::new();
    let mut add = |tenant: i64, basis: &str, n: i64| {
        let e = hits.entry(tenant).or_default();
        e.0.insert(basis.to_string());
        e.1 += n;
    };

    if want("failed_jobs") {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT tenant_id, COUNT(*) FROM cloud_jobs \
             WHERE status IN ('failed','needs_auth','uncertain') AND updated_at >= ? AND updated_at <= ? \
             GROUP BY tenant_id",
        )
        .bind(started_at)
        .bind(end)
        .fetch_all(pool)
        .await?;
        for (tenant, n) in rows {
            add(tenant, "failed_jobs", n);
        }
    }
    if want("runs") {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT tenant_id, COUNT(*) FROM runs \
             WHERE outcome IN ('failed','needs_auth','uncertain') AND created_at >= ? AND created_at <= ? \
             GROUP BY tenant_id",
        )
        .bind(started_at)
        .bind(end)
        .fetch_all(pool)
        .await?;
        for (tenant, n) in rows {
            add(tenant, "runs", n);
        }
    }
    if want("devices") {
        let from = started_at.saturating_sub(24 * 3600);
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT tenant_id, COUNT(*) FROM devices \
             WHERE last_seen_at >= ? AND last_seen_at <= ? \
             GROUP BY tenant_id",
        )
        .bind(from)
        .bind(end)
        .fetch_all(pool)
        .await?;
        for (tenant, n) in rows {
            add(tenant, "devices", n);
        }
    }
    for &tid in extra_tenant_ids {
        add(tid, "manual", 0);
    }

    let mut out: Vec<Candidate> = Vec::new();
    for (tenant, (basis, evidence)) in hits {
        let row: Option<(String, String, i64)> =
            sqlx::query_as("SELECT email, status, is_admin FROM tenants WHERE id = ?")
                .bind(tenant)
                .fetch_optional(pool)
                .await?;
        let Some((email, status, is_admin)) = row else {
            continue;
        };
        if status != "active" || is_admin != 0 || crate::membership_gifts::is_test_email(&email) {
            continue;
        }
        let tier = crate::membership::effective_tier(pool, TenantId(tenant), now)
            .await
            .unwrap_or(Tier::Free);
        let tier_name = tier.as_str().to_string();
        let suggested = suggested_tier(&tier_name).as_str().to_string();
        out.push(Candidate {
            tenant_id: tenant,
            email,
            tier: tier_name,
            suggested_tier: suggested,
            basis: basis.into_iter().collect::<Vec<_>>().join(","),
            evidence,
        });
    }
    out.sort_by(|a, b| {
        b.evidence
            .cmp(&a.evidence)
            .then(a.tenant_id.cmp(&b.tenant_id))
    });
    // 按影响档位分组汇总
    let mut groups: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for c in &out {
        *groups.entry(c.suggested_tier.clone()).or_insert(0) += 1;
    }
    let groups_json: Vec<Value> = groups
        .into_iter()
        .map(|(tier, count)| {
            let name = Tier::from_plan(&tier)
                .map(|t| t.display_name())
                .unwrap_or("Starter");
            json!({"tier": tier, "tier_name": name, "count": count})
        })
        .collect();
    Ok(json!({
        "window": {"started_at": started_at, "ended_at": end, "device_pad_secs": 24 * 3600},
        "basis": include_set,
        "total": out.len(),
        "groups": groups_json,
        "candidates": out,
        "summary": list_summary(&out.iter().map(|c| c.tenant_id).collect::<Vec<_>>()),
    }))
}

// ---------------------------------------------------------------------------
// 补偿批次
// ---------------------------------------------------------------------------

/// 创建补偿批次（不发放）。返回批次行。
///
/// - 事件必须存在且未关闭；
/// - 档位与时长经 [`normalize_grant`] 校验；
/// - `tenant_ids` 去重后 1..=2000，且每个都必须是存在的普通/非测试账号；
/// - 同一批次键唯一：同一事件同 `scope` + 序号天然不重复；
/// - 人数 > 50 或总时长 >= 30 天×人数 的批次在发放时必须二次确认（见 [`run_batch`]）。
#[allow(clippy::too_many_arguments)]
pub async fn create_batch(
    pool: &SqlitePool,
    operator: &str,
    incident_id: i64,
    tier_raw: &str,
    days: i64,
    months: i64,
    scope: &str,
    public_note: &str,
    reason: &str,
    tenant_ids: &[i64],
    policy_version: &str,
    now: i64,
) -> Result<Batch> {
    let incident: Option<Incident> =
        sqlx::query_as::<_, Incident>("SELECT * FROM service_incidents WHERE id = ?")
            .bind(incident_id)
            .fetch_optional(pool)
            .await?;
    let Some(incident) = incident else {
        bail!("故障事件不存在");
    };
    if incident.status == "closed" {
        bail!("故障事件已关闭，不能新建补偿批次");
    }
    let (tier, days, months) = normalize_grant(tier_raw, days, months)?;
    let reason = clean(reason, 300);
    if reason.is_empty() {
        bail!("补偿批次必须填写内部原因");
    }
    let public_note = clean(public_note, 400);
    if public_note.is_empty() {
        bail!("补偿批次必须填写公开说明（会出现在给用户的通知里）");
    }
    let scope = clean(scope, 20);
    let scope = if scope.is_empty() {
        "all".to_string()
    } else {
        scope
    };
    let mut ids: Vec<i64> = tenant_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() as i64 > MAX_RECIPIENTS {
        bail!("请选择 1–{MAX_RECIPIENTS} 位受补偿用户");
    }
    // 校验名单：普通、正常、非测试邮箱
    let mut affected: Vec<(i64, String)> = Vec::with_capacity(ids.len());
    for &tid in &ids {
        let row: Option<(String, String, i64)> =
            sqlx::query_as("SELECT email, status, is_admin FROM tenants WHERE id = ?")
                .bind(tid)
                .fetch_optional(pool)
                .await?;
        let Some((email, status, is_admin)) = row else {
            bail!("名单中的账号 #{tid} 不存在");
        };
        if status != "active" {
            bail!("名单中的账号 #{tid} 已封禁，不能参与补偿");
        }
        if is_admin != 0 || crate::membership_gifts::is_test_email(&email) {
            bail!("名单中的账号 #{tid} 是管理员或测试账号，不参与自动补偿");
        }
        let t = crate::membership::effective_tier(pool, TenantId(tid), now)
            .await
            .unwrap_or(Tier::Free);
        affected.push((tid, t.as_str().to_string()));
    }
    let policy_version = if policy_version.trim().is_empty() {
        "v1".to_string()
    } else {
        clean(policy_version, 20)
    };
    let summary = list_summary(&ids);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let seq = next_seq(&mut tx, incident_id).await?;
    let batch_key = format!("incident:{incident_id}:{scope}:{seq}");
    let batch_id: i64 = sqlx::query_scalar(
        "INSERT INTO service_incident_batches \
         (incident_id, batch_key, tier, days, months, scope, public_note, reason, summary, \
          policy_version, status, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'open', ?, ?, ?) RETURNING id",
    )
    .bind(incident_id)
    .bind(&batch_key)
    .bind(tier.as_str())
    .bind(days)
    .bind(months)
    .bind(&scope)
    .bind(&public_note)
    .bind(&reason)
    .bind(&summary)
    .bind(&policy_version)
    .bind(operator)
    .bind(now)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    for (tid, at) in &affected {
        sqlx::query(
            "INSERT INTO service_incident_recipients \
             (batch_id, tenant_id, affected_tier, status, created_at, updated_at) \
             VALUES (?, ?, ?, 'pending', ?, ?)",
        )
        .bind(batch_id)
        .bind(tid)
        .bind(at)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    audit::record(
        pool,
        None,
        operator,
        "service.incident.batch.create",
        &format!(
            "事件 #{incident_id} 批次 {batch_key}：{} {} → {}",
            tier.as_str(),
            duration_text(months, days),
            summary
        ),
    )
    .await?;
    let row: Batch =
        sqlx::query_as::<_, Batch>("SELECT * FROM service_incident_batches WHERE id = ?")
            .bind(batch_id)
            .fetch_one(pool)
            .await?;
    Ok(row)
}

async fn next_seq(conn: &mut SqliteConnection, incident_id: i64) -> Result<i64> {
    // 取已有批次号里的最大序号 + 1，而不是 COUNT(*)+1：删过批次或以后加归档时不会撞唯一键
    let max_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(CAST(substr(batch_key, length(rtrim(batch_key, '0123456789')) + 1) AS INTEGER)), 0) \
         FROM service_incident_batches WHERE incident_id = ? AND scope <> 'manual' AND batch_key LIKE ?",
    )
    .bind(incident_id)
    .bind(format!("incident:{incident_id}:%"))
    .fetch_one(&mut *conn)
    .await?;
    Ok(max_seq + 1)
}

/// 批次是否需要二次确认（人数 > 50 或总时长 >= 30 天/人且人数 > 5，或总人天 >= 1500）。
pub fn needs_confirm(batch: &Batch, recipients: i64) -> bool {
    let per = if batch.months > 0 {
        batch.months * 30
    } else {
        batch.days
    };
    recipients > CONFIRM_RECIPIENT_THRESHOLD
        || per >= 30 && recipients > 5
        || per * recipients >= 1500
}

/// 发放一个批次。`confirm=false` 时若命中二次确认阈值直接拒绝（返回需确认的提示），
/// 已有成功项直接跳过（幂等），只有 `pending` / `failed` 的名单项会尝试发放；
/// 失败项保留失败原因与尝试次数，可再次调用只重试失败项。
pub async fn run_batch(
    pool: &SqlitePool,
    operator: &str,
    batch_id: i64,
    confirm: bool,
    now: i64,
) -> Result<Value> {
    let batch: Option<Batch> =
        sqlx::query_as::<_, Batch>("SELECT * FROM service_incident_batches WHERE id = ?")
            .bind(batch_id)
            .fetch_optional(pool)
            .await?;
    let Some(batch) = batch else {
        bail!("补偿批次不存在");
    };
    let incident: Option<Incident> =
        sqlx::query_as::<_, Incident>("SELECT * FROM service_incidents WHERE id = ?")
            .bind(batch.incident_id)
            .fetch_optional(pool)
            .await?;
    let Some(incident) = incident else {
        bail!("故障事件不存在");
    };
    let recipients: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, tenant_id, status FROM service_incident_recipients WHERE batch_id = ? ORDER BY id",
    )
    .bind(batch_id)
    .fetch_all(pool)
    .await?;
    let total = recipients.len() as i64;
    if total == 0 {
        bail!("批次没有受补偿名单");
    }
    if !confirm && needs_confirm(&batch, total) {
        bail!(
            "该批次为高金额/大范围补偿（{total} 人），需二次确认后才会发放（带 confirm=true 重新提交）"
        );
    }
    let tier = Tier::from_plan(&batch.tier).ok_or_else(|| anyhow::anyhow!("批次补偿套餐无效"))?;
    // 抢占执行权：条件更新保证两名管理员同时点「执行」时只有一个请求真正发放；
    // 进程崩溃留下的 running 超过 10 分钟视为陈旧，可被重新接管。
    let stale_before = now - 600;
    let claimed = sqlx::query(
        "UPDATE service_incident_batches SET status = 'running', updated_at = ? \
         WHERE id = ? AND (status <> 'running' OR updated_at < ?)",
    )
    .bind(now)
    .bind(batch_id)
    .bind(stale_before)
    .execute(pool)
    .await?
    .rows_affected();
    if claimed != 1 {
        bail!("该批次正在执行中，请稍后刷新查看结果");
    }
    let (ok, failed, skipped) =
        match apply_recipients(pool, &batch, &incident, tier, &recipients, now).await {
            Ok(result) => result,
            Err(e) => {
                // 发放过程异常中断：把状态退回执行前，管理员可立即重试（已成功的逐户幂等跳过）
                let _ = sqlx::query(
                    "UPDATE service_incident_batches SET status = ?, updated_at = ? \
                     WHERE id = ? AND status = 'running'",
                )
                .bind(&batch.status)
                .bind(now)
                .bind(batch_id)
                .execute(pool)
                .await;
                return Err(e);
            }
        };
    // 汇总批次状态
    let stats = batch_stats(pool, batch_id).await?;
    let status = if stats["failed"].as_i64().unwrap_or(0) > 0 {
        "partial"
    } else {
        "done"
    };
    sqlx::query("UPDATE service_incident_batches SET status = ?, updated_at = ? WHERE id = ?")
        .bind(status)
        .bind(now)
        .bind(batch_id)
        .execute(pool)
        .await?;
    audit::record(
        pool,
        None,
        operator,
        "service.incident.batch.run",
        &format!(
            "事件 #{} 批次 {}：成功 {ok} 失败 {failed} 跳过 {skipped}",
            batch.incident_id, batch.batch_key
        ),
    )
    .await?;
    Ok(json!({
        "ok": true,
        "batch_id": batch_id,
        "batch_key": batch.batch_key,
        "status": status,
        "granted": ok,
        "failed": failed,
        "skipped": skipped,
        "stats": stats,
    }))
}

/// 逐户发放（事务内），通知在事务外写。返回（本次成功，本次失败，本次跳过/幂等）。
async fn apply_recipients(
    pool: &SqlitePool,
    batch: &Batch,
    incident: &Incident,
    tier: Tier,
    recipients: &[(i64, i64, String)],
    now: i64,
) -> Result<(usize, usize, usize)> {
    let mut ok = 0;
    let mut failed = 0;
    let mut skipped = 0;
    for (rid, tenant, status) in recipients {
        if status == "granted" {
            skipped += 1;
            continue;
        }
        let tid = *tenant;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let res: Result<(i64, i64)> = async {
            // 已有权益记录（同批同户）：说明之前发放过，直接视为已发放（幂等）
            let granted: Option<(i64, i64)> = sqlx::query_as(
                "SELECT starts_at, ends_at FROM membership_grants WHERE batch_key = ? AND tenant_id = ? AND status = 'granted'",
            )
            .bind(&batch.batch_key)
            .bind(tid)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((start, end)) = granted {
                sqlx::query(
                    "UPDATE service_incident_recipients SET status = 'granted', error = '', \
                     starts_at = ?, ends_at = ?, updated_at = ? WHERE id = ?",
                )
                .bind(start)
                .bind(end)
                .bind(now)
                .bind(rid)
                .execute(&mut *tx)
                .await?;
                return Ok((start, end));
            }
            let (start, end) = billing::grant_subscription(
                &mut tx,
                GrantSpec {
                    tenant_id: tid,
                    tier,
                    source: "compensation",
                    source_ref: &format!("{}:{tid}", batch.batch_key),
                    base: 0,
                    days: batch.days,
                    months: batch.months,
                    now,
                },
            )
            .await?;
            sqlx::query(
                "INSERT INTO membership_grants \
                 (batch_key, tenant_id, tier, days, months, status, reason, operator, starts_at, ends_at, created_at) \
                 VALUES (?, ?, ?, ?, ?, 'granted', ?, ?, ?, ?, ?) \
                 ON CONFLICT(batch_key, tenant_id) DO UPDATE SET status = 'granted', \
                   starts_at = excluded.starts_at, ends_at = excluded.ends_at",
            )
            .bind(&batch.batch_key)
            .bind(tid)
            .bind(tier.as_str())
            .bind(batch.days.max(0))
            .bind(batch.months.max(0))
            .bind(&batch.reason)
            .bind(&batch.created_by)
            .bind(start)
            .bind(end)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE service_incident_recipients SET status = 'granted', error = '', attempts = attempts + 1, \
                 starts_at = ?, ends_at = ?, updated_at = ? WHERE id = ?",
            )
            .bind(start)
            .bind(end)
            .bind(now)
            .bind(rid)
            .execute(&mut *tx)
            .await?;
            Ok((start, end))
        }
        .await;
        match res {
            Ok((_start, end)) => {
                tx.commit().await?;
                ok += 1;
                if let Err(e) =
                    crate::membership_downgrade::resume_if_covered(pool, TenantId(tid), now).await
                {
                    tracing::warn!("补偿后恢复暂停任务失败 tid={tid}: {e:#}");
                }
                notify_recipient(pool, batch, incident, tier, tid, end, now).await;
            }
            Err(e) => {
                tx.rollback().await.ok();
                tracing::warn!("补偿批次 {} 租户 {tid} 失败: {e:#}", batch.batch_key);
                failed += 1;
                let _ = sqlx::query(
                    "UPDATE service_incident_recipients SET status = 'failed', error = ?, \
                     attempts = attempts + 1, updated_at = ? WHERE id = ?",
                )
                .bind(clean(&format!("{e:#}"), 300))
                .bind(now)
                .bind(rid)
                .execute(pool)
                .await;
            }
        }
    }
    Ok((ok, failed, skipped))
}

/// 单户补偿通知（方案 §3.12 第 5 步：故障时间、补偿时长、起止时间、会员权益、到期后规则）。
/// 幂等：`dedup = incident:{batch_id}:{tenant_id}`；成功后回写 `notified_at`。
async fn notify_recipient(
    pool: &SqlitePool,
    batch: &Batch,
    incident: &Incident,
    tier: Tier,
    tenant: i64,
    end: i64,
    now: i64,
) {
    let fault_window = if incident.ended_at > 0 {
        format!(
            "{} 至 {}",
            fmt_time(incident.started_at),
            fmt_time(incident.ended_at)
        )
    } else {
        format!("{} 起", fmt_time(incident.started_at))
    };
    let mut body = format!(
        "因「{}」故障（{fault_window}）影响你的云端服务，已补偿 {} {}，有效期至 {}。\
         补偿从当时有效期末接续（没有有效会员则从发放时刻开始），不生成订单、不自动续费、不影响首购优惠；\
         到期后按 Free 规则执行。",
        incident.title,
        duration_text(batch.months, batch.days),
        tier_label(tier),
        fmt_time(end),
    );
    if !incident.recovery_note.trim().is_empty() {
        body.push_str(&format!("恢复说明：{}。", incident.recovery_note.trim()));
    }
    let public_note = batch.public_note.trim().trim_end_matches(['。', '.']);
    if !public_note.is_empty() {
        body = format!("{public_note}。{body}");
    }
    let dedup = format!("incident:{}:{tenant}", batch.id);
    let notice_id = crate::notices::create(
        pool,
        tenant,
        "membership",
        &dedup,
        &format!("故障补偿：已赠送 {}", tier_label(tier)),
        &body,
        now,
    )
    .await
    .unwrap_or(0);
    if notice_id > 0 {
        let _ = sqlx::query(
            "UPDATE service_incident_recipients SET notified_at = ?, updated_at = ? \
             WHERE batch_id = ? AND tenant_id = ? AND notified_at = 0",
        )
        .bind(now)
        .bind(now)
        .bind(batch.id)
        .bind(tenant)
        .execute(pool)
        .await;
    }
}

/// 批次统计：成功、失败、待发、已通知、未读（通知存在但 read_at 为空）。
pub async fn batch_stats(pool: &SqlitePool, batch_id: i64) -> Result<Value> {
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM service_incident_recipients WHERE batch_id = ?")
            .bind(batch_id)
            .fetch_one(pool)
            .await?;
    let granted: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM service_incident_recipients WHERE batch_id = ? AND status = 'granted'",
    )
    .bind(batch_id)
    .fetch_one(pool)
    .await?;
    let failed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM service_incident_recipients WHERE batch_id = ? AND status = 'failed'",
    )
    .bind(batch_id)
    .fetch_one(pool)
    .await?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM service_incident_recipients WHERE batch_id = ? AND status = 'pending'",
    )
    .bind(batch_id)
    .fetch_one(pool)
    .await?;
    let notified: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM service_incident_recipients WHERE batch_id = ? AND notified_at > 0",
    )
    .bind(batch_id)
    .fetch_one(pool)
    .await?;
    // 未读：已通知但对应 user_notices 没有 read_at
    let unread: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM service_incident_recipients r \
         JOIN user_notices n ON n.tenant_id = r.tenant_id AND n.dedup = 'incident:' || r.batch_id || ':' || r.tenant_id \
         WHERE r.batch_id = ? AND r.notified_at > 0 AND n.read_at IS NULL",
    )
    .bind(batch_id)
    .fetch_one(pool)
    .await?;
    Ok(json!({
        "total": total,
        "granted": granted,
        "failed": failed,
        "pending": pending,
        "notified": notified,
        "unread": unread,
    }))
}

/// 批次明细（管理端查看名单、失败原因与通知状态）。
pub async fn batch_detail(pool: &SqlitePool, batch_id: i64) -> Result<Value> {
    let batch: Option<Batch> =
        sqlx::query_as::<_, Batch>("SELECT * FROM service_incident_batches WHERE id = ?")
            .bind(batch_id)
            .fetch_optional(pool)
            .await?;
    let Some(batch) = batch else {
        bail!("补偿批次不存在");
    };
    let incident: Option<Incident> =
        sqlx::query_as::<_, Incident>("SELECT * FROM service_incidents WHERE id = ?")
            .bind(batch.incident_id)
            .fetch_optional(pool)
            .await?;
    // (id, tenant_id, email, affected_tier, status, error, attempts, starts_at, ends_at, notified_at, read_at)
    type DetailRow = (
        i64,
        i64,
        String,
        String,
        String,
        String,
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
    );
    let rows: Vec<DetailRow> = sqlx::query_as(
        "SELECT r.id, r.tenant_id, t.email, r.affected_tier, r.status, r.error, r.attempts, \
                    r.starts_at, r.ends_at, r.notified_at, n.read_at \
             FROM service_incident_recipients r \
             JOIN tenants t ON t.id = r.tenant_id \
             LEFT JOIN user_notices n ON n.tenant_id = r.tenant_id \
               AND n.dedup = 'incident:' || r.batch_id || ':' || r.tenant_id \
             WHERE r.batch_id = ? ORDER BY r.id",
    )
    .bind(batch_id)
    .fetch_all(pool)
    .await?;
    let recipients: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                tenant_id,
                email,
                affected_tier,
                status,
                error,
                attempts,
                starts_at,
                ends_at,
                notified_at,
                read_at,
            )| {
                json!({
                    "id": id,
                    "tenant_id": tenant_id,
                    "email": email,
                    "affected_tier": affected_tier,
                    "status": status,
                    "error": error,
                    "attempts": attempts,
                    "starts_at": starts_at,
                    "ends_at": ends_at,
                    "notified_at": notified_at,
                    "read_at": read_at,
                    "unread": notified_at > 0 && read_at.is_none(),
                })
            },
        )
        .collect();
    let stats = batch_stats(pool, batch_id).await?;
    let mut v = serde_json::to_value(&batch)?;
    v["needs_confirm"] = json!(needs_confirm(&batch, stats["total"].as_i64().unwrap_or(0)));
    v["stats"] = stats;
    v["incident"] = serde_json::to_value(&incident)?;
    v["recipients"] = json!(recipients);
    Ok(v)
}

/// 导出批次结果 CSV（供客服跟进）。字段：批次标识、事件、邮箱、账号、受影响档位、
/// 补偿结果、失败原因、尝试次数、开始/结束时间、是否已通知、是否已读。
/// CSV 单元格转义：与前端 `src/runExport.ts` 同一套规则——以 `= + - @` 或制表符 / 回车
/// 开头的字段前置单引号防公式注入（邮箱等字段用户可控），再按 RFC 4180 处理引号与换行。
fn csv_field(v: &str) -> String {
    let guarded = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{v}")
    } else {
        v.to_string()
    };
    let needs_quote = guarded.contains(',')
        || guarded.contains('"')
        || guarded.contains('\n')
        || guarded.contains('\r');
    if needs_quote {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

pub async fn export_batch_csv(pool: &SqlitePool, batch_id: i64) -> Result<String> {
    let detail = batch_detail(pool, batch_id).await?;
    let batch: Batch =
        sqlx::query_as::<_, Batch>("SELECT * FROM service_incident_batches WHERE id = ?")
            .bind(batch_id)
            .fetch_one(pool)
            .await?;
    let mut out = String::from(
        "batch_key,incident_id,tenant_id,email,affected_tier,status,error,attempts,starts_at,ends_at,notified,read\n",
    );
    let empty: Vec<Value> = Vec::new();
    for r in detail["recipients"].as_array().unwrap_or(&empty) {
        let row = [
            csv_field(&batch.batch_key),
            batch.incident_id.to_string(),
            r["tenant_id"].as_i64().unwrap_or(0).to_string(),
            csv_field(r["email"].as_str().unwrap_or("")),
            csv_field(r["affected_tier"].as_str().unwrap_or("")),
            csv_field(r["status"].as_str().unwrap_or("")),
            csv_field(r["error"].as_str().unwrap_or("")),
            r["attempts"].as_i64().unwrap_or(0).to_string(),
            fmt_time(r["starts_at"].as_i64().unwrap_or(0)),
            fmt_time(r["ends_at"].as_i64().unwrap_or(0)),
            if r["notified_at"].as_i64().unwrap_or(0) > 0 {
                "yes"
            } else {
                "no"
            }
            .to_string(),
            if r["read_at"].is_null() { "no" } else { "yes" }.to_string(),
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }
    Ok(out)
}

/// 重试批次里的失败项（等价于 `run_batch`，仅失败项会被再次尝试；不会重复发已成功的）。
pub async fn retry_batch(
    pool: &SqlitePool,
    operator: &str,
    batch_id: i64,
    now: i64,
) -> Result<Value> {
    let failed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM service_incident_recipients WHERE batch_id = ? AND status = 'failed'",
    )
    .bind(batch_id)
    .fetch_one(pool)
    .await?;
    if failed == 0 {
        bail!("该批次没有失败项需要重试");
    }
    // 重试不触发二次确认（批次创建时已经确认过策略；重试只补发失败项）
    run_batch(pool, operator, batch_id, true, now).await
}

// ---------------------------------------------------------------------------
// 单用户手动补偿
// ---------------------------------------------------------------------------

/// 管理员对单个用户手工补偿：必须填写原因并关联故障事件或客服工单。
/// `batch_key` 形如 `manual:{incident_id 或 0}:{ticket}:{tenant}`，同键幂等不重复加时长。
#[allow(clippy::too_many_arguments)]
pub async fn manual_compensate(
    pool: &SqlitePool,
    operator: &str,
    tenant: i64,
    tier_raw: &str,
    days: i64,
    months: i64,
    reason: &str,
    incident_id: Option<i64>,
    ticket: &str,
    public_note: &str,
    now: i64,
) -> Result<Value> {
    let reason = clean(reason, 300);
    if reason.is_empty() {
        bail!("单用户补偿必须填写原因");
    }
    let ticket = clean(ticket, 60);
    if incident_id.unwrap_or(0) <= 0 && ticket.is_empty() {
        bail!("单用户补偿必须关联故障事件或客服工单号");
    }
    let (tier, days, months) = normalize_grant(tier_raw, days, months)?;
    let row: Option<(String, String, i64)> =
        sqlx::query_as("SELECT email, status, is_admin FROM tenants WHERE id = ?")
            .bind(tenant)
            .fetch_optional(pool)
            .await?;
    let Some((email, status, is_admin)) = row else {
        bail!("目标用户不存在");
    };
    if status != "active" {
        bail!("目标用户已封禁，不能补偿");
    }
    if is_admin != 0 || crate::membership_gifts::is_test_email(&email) {
        bail!("管理员或测试账号不参与补偿");
    }
    let incident_id = incident_id.unwrap_or(0);
    if incident_id > 0 {
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM service_incidents WHERE id = ?")
            .bind(incident_id)
            .fetch_one(pool)
            .await?;
        if exists == 0 {
            bail!("关联的故障事件不存在");
        }
    }
    let public_note = clean(public_note, 400);
    let batch_key = if ticket.is_empty() {
        format!("manual:{incident_id}:u{tenant}")
    } else {
        format!("manual:{incident_id}:{ticket}:u{tenant}")
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<(i64, i64)> = sqlx::query_as(
        "SELECT starts_at, ends_at FROM membership_grants WHERE batch_key = ? AND tenant_id = ? AND status = 'granted'",
    )
    .bind(&batch_key)
    .bind(tenant)
    .fetch_optional(&mut *tx)
    .await?;
    let (start, end, already) = if let Some((s, e)) = existing {
        tx.commit().await?;
        (s, e, true)
    } else {
        let (start, end) = billing::grant_subscription(
            &mut tx,
            GrantSpec {
                tenant_id: tenant,
                tier,
                source: "compensation",
                source_ref: &batch_key,
                base: 0,
                days,
                months,
                now,
            },
        )
        .await?;
        sqlx::query(
            "INSERT INTO membership_grants \
             (batch_key, tenant_id, tier, days, months, status, reason, operator, starts_at, ends_at, created_at) \
             VALUES (?, ?, ?, ?, ?, 'granted', ?, ?, ?, ?, ?) \
             ON CONFLICT(batch_key, tenant_id) DO UPDATE SET status = 'granted', \
               starts_at = excluded.starts_at, ends_at = excluded.ends_at",
        )
        .bind(&batch_key)
        .bind(tenant)
        .bind(tier.as_str())
        .bind(days)
        .bind(months)
        .bind(&reason)
        .bind(operator)
        .bind(start)
        .bind(end)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        (start, end, false)
    };
    if !already {
        let title = if incident_id > 0 {
            sqlx::query_scalar::<_, String>("SELECT title FROM service_incidents WHERE id = ?")
                .bind(incident_id)
                .fetch_optional(pool)
                .await?
                .unwrap_or_default()
        } else {
            String::new()
        };
        let body = format!(
            "因「{}」对你造成的影响，已人工补偿 {} {}，有效期至 {}。补偿接续当前会员有效期末（没有有效会员则从发放时刻开始），不生成订单、不自动续费、不影响首购优惠；到期后按 Free 规则执行。{}",
            if title.is_empty() {
                "服务异常"
            } else {
                &title
            },
            duration_text(months, days),
            tier_label(tier),
            fmt_time(end),
            if ticket.is_empty() {
                String::new()
            } else {
                format!("工单号：{ticket}。")
            }
        );
        let dedup = format!("compensation:{batch_key}");
        let title_text = format!("故障补偿：已赠送 {}", tier_label(tier));
        let body = if public_note.is_empty() {
            body
        } else {
            format!("{public_note}。{body}")
        };
        let _ = crate::notices::create(pool, tenant, "membership", &dedup, &title_text, &body, now)
            .await;
        if let Err(e) =
            crate::membership_downgrade::resume_if_covered(pool, TenantId(tenant), now).await
        {
            tracing::warn!("单用户补偿后恢复暂停任务失败 tid={tenant}: {e:#}");
        }
        audit::record(
            pool,
            Some(TenantId(tenant)),
            operator,
            "service.incident.compensate",
            &format!(
                "单用户补偿 {email}：{} {}，事件 {}，工单 {}，原因：{reason}",
                tier.as_str(),
                duration_text(months, days),
                if incident_id > 0 {
                    format!("#{incident_id}")
                } else {
                    "无".into()
                },
                if ticket.is_empty() { "无" } else { &ticket }
            ),
        )
        .await?;
    }
    Ok(json!({
        "ok": true,
        "batch_key": batch_key,
        "tenant_id": tenant,
        "email": email,
        "tier": tier.as_str(),
        "days": days,
        "months": months,
        "starts_at": start,
        "ends_at": end,
        "already": already,
    }))
}

/// 关闭事件（不允许再建新批次；已有批次仍可重试失败项）。
pub async fn close_incident(
    pool: &SqlitePool,
    operator: &str,
    incident_id: i64,
    now: i64,
) -> Result<Value> {
    let cur: Option<Incident> =
        sqlx::query_as::<_, Incident>("SELECT * FROM service_incidents WHERE id = ?")
            .bind(incident_id)
            .fetch_optional(pool)
            .await?;
    let Some(cur) = cur else {
        bail!("故障事件不存在");
    };
    if cur.status == "closed" {
        bail!("故障事件已关闭");
    }
    if cur.ended_at == 0 {
        bail!("关闭事件前请先填写恢复时间");
    }
    sqlx::query("UPDATE service_incidents SET status = 'closed', updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(incident_id)
        .execute(pool)
        .await?;
    audit::record(
        pool,
        None,
        operator,
        "service.incident.close",
        &format!("关闭故障事件 #{incident_id}"),
    )
    .await?;
    Ok(json!({"ok": true, "id": incident_id, "status": "closed"}))
}

/// 用户侧补偿记录（会员中心展示最近收到的故障补偿）。
pub async fn my_compensations(pool: &SqlitePool, tenant: TenantId, limit: i64) -> Result<Value> {
    type MineRow = (i64, String, String, String, i64, i64, i64, i64, Option<i64>);
    let rows: Vec<MineRow> = sqlx::query_as(
        "SELECT b.id, b.batch_key, COALESCE(i.title, ''), b.tier, b.days, b.months, \
                r.ends_at, r.notified_at, n.read_at \
         FROM service_incident_recipients r \
         JOIN service_incident_batches b ON b.id = r.batch_id \
         LEFT JOIN service_incidents i ON i.id = b.incident_id \
         LEFT JOIN user_notices n ON n.tenant_id = r.tenant_id \
           AND n.dedup = 'incident:' || r.batch_id || ':' || r.tenant_id \
         WHERE r.tenant_id = ? AND r.status = 'granted' \
         ORDER BY r.ends_at DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(
            |(batch_id, key, incident_title, tier, days, months, ends_at, notified_at, read_at)| {
                json!({
                    "batch_id": batch_id,
                    "batch_key": key,
                    "incident_title": incident_title,
                    "tier": tier,
                    "tier_name": Tier::from_plan(&tier).map(|t| t.display_name()).unwrap_or("Starter"),
                    "days": days,
                    "months": months,
                    "ends_at": ends_at,
                    "notified_at": notified_at,
                    "unread": notified_at > 0 && read_at.is_none(),
                })
            },
        )
        .collect();
    Ok(json!({"items": items}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_grant_accepts_paid_tiers_and_rejects_bad_ranges() {
        assert!(normalize_grant("starter", 7, 0).is_ok());
        assert!(normalize_grant("max", 0, 1).is_ok());
        assert!(normalize_grant("free", 7, 0).is_err());
        assert!(normalize_grant("legacy_pro", 7, 0).is_err());
        assert!(normalize_grant("starter", 0, 0).is_err());
        assert!(normalize_grant("starter", 7, 1).is_err());
        assert!(normalize_grant("starter", 999, 0).is_err());
        assert!(normalize_grant("starter", 0, 13).is_err());
    }

    #[test]
    fn suggested_tier_keeps_paid_and_maps_free_to_starter() {
        assert_eq!(suggested_tier("free"), Tier::Starter);
        assert_eq!(suggested_tier("legacy_invite"), Tier::Starter);
        assert_eq!(suggested_tier("plus"), Tier::Plus);
        assert_eq!(suggested_tier("max"), Tier::Max);
    }

    #[test]
    fn csv_field_guards_against_formula_injection() {
        assert_eq!(csv_field("=cmd|' /C calc'!A0"), "'=cmd|' /C calc'!A0");
        assert_eq!(csv_field("=1+1,2"), "\"'=1+1,2\"");
        assert_eq!(csv_field("+1+1"), "'+1+1");
        assert_eq!(csv_field("-2"), "'-2");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("\tx"), "'\tx");
        assert_eq!(csv_field("a@b.com"), "a@b.com");
        assert_eq!(csv_field("a,\"b\""), "\"a,\"\"b\"\"\"");
    }

    #[test]
    fn list_summary_is_order_independent_and_dedups() {
        let a = list_summary(&[3, 1, 2, 2]);
        let b = list_summary(&[1, 2, 3]);
        assert_eq!(a, b);
        assert!(a.starts_with("3 人 · 名单摘要 "));
        assert_ne!(a, list_summary(&[1, 2, 3, 4]));
    }
}
