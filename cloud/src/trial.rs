//! 云端体验只在首次成功交接的写事务内开始。策略未启用时保持旧客户端的原有规则。
use crate::{
    membership::{self, Tier},
    models::TenantId,
    quota::Limits,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool};

const KEY: &str = "cloud_trial_v1";
const DAY: i64 = 86400;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub open: bool,
    pub days: i64,
    pub tasks: i64,
    pub accounts: i64,
    pub runs: i64,
    pub ai: i64,
    pub daily_slots: i64,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            open: true,
            days: 7,
            tasks: 3,
            accounts: 3,
            runs: 15,
            ai: 10,
            daily_slots: 50,
        }
    }
}
impl Policy {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=30).contains(&self.days)
                && (1..=5).contains(&self.tasks)
                && (1..=8).contains(&self.accounts)
                && (1..=80).contains(&self.runs)
                && (0..=80).contains(&self.ai)
                && (1..=10000).contains(&self.daily_slots),
            "体验设置超出范围，请核对各项上限"
        );
        Ok(())
    }
    fn limits(&self) -> Limits {
        Limits {
            tasks: self.tasks,
            credentials: self.accounts,
            cloud_runs: self.runs,
            ai_daily_limit: self.ai,
            ..Tier::Free.limits()
        }
    }
    fn view(&self, state: &str, end: Option<i64>) -> Value {
        json!({"state":state,"days":self.days,"tasks":self.tasks,"accounts":self.accounts,"runs":self.runs,"ai":self.ai,"ends_at":end})
    }
}
async fn policy(db: &mut SqliteConnection) -> Result<Option<Policy>> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key=?")
        .bind(KEY)
        .fetch_optional(db)
        .await?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}
pub async fn enabled_in(db: &mut SqliteConnection) -> Result<bool> {
    Ok(policy(db).await?.is_some())
}
pub async fn enabled(pool: &SqlitePool) -> Result<bool> {
    enabled_in(&mut *pool.acquire().await?).await
}
pub fn free() -> Limits {
    Limits {
        tasks: 0,
        credentials: 0,
        cloud_runs: 0,
        ai_daily_limit: 0,
        ..Tier::Free.limits()
    }
}

struct Access {
    state: &'static str,
    terms: Policy,
    end: Option<i64>,
}
async fn slots_used(db: &mut SqliteConnection, start: i64) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT activations FROM trial_daily_slots WHERE window_start=?")
            .bind(start)
            .fetch_optional(db)
            .await?
            .unwrap_or(0),
    )
}

async fn availability(db: &mut SqliteConnection, terms: &Policy, now: i64) -> Result<&'static str> {
    if !terms.open {
        return Ok("unavailable");
    }
    let start = crate::usage::window_in(db, now).await?.start;
    Ok(if slots_used(db, start).await? < terms.daily_slots {
        "eligible"
    } else {
        "full"
    })
}

async fn access(db: &mut SqliteConnection, id: TenantId, now: i64) -> Result<Option<Access>> {
    let Some(terms) = policy(db).await? else {
        return Ok(None);
    };
    let row: Option<(String, i64, String)> =
        sqlx::query_as("SELECT kind, ends_at, terms FROM cloud_trials WHERE tenant_id=?")
            .bind(id.0)
            .fetch_optional(&mut *db)
            .await?;
    if let Some((kind, end, raw)) = row {
        let state = if end <= now {
            "expired"
        } else if kind == "transition" {
            "transition"
        } else {
            "active"
        };
        return Ok(Some(Access {
            state,
            terms: serde_json::from_str(&raw)?,
            end: Some(end),
        }));
    }
    // 已经享受过订阅（包括赠礼）不再因到期、退款或暂停取得第二份体验。
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM subscriptions WHERE tenant_id=? AND starts_at<=? AND ends_at>starts_at
         AND tier IN ('starter','plus','pro','max'))"
    ).bind(id.0).bind(now).fetch_one(&mut *db).await?;
    let state = if used { "expired" } else { "eligible" };
    Ok(Some(Access {
        state,
        terms,
        end: None,
    }))
}
pub async fn view(pool: &SqlitePool, id: Option<TenantId>, now: i64) -> Result<Option<Value>> {
    let mut db = pool.acquire().await?;
    let Some(id) = id else {
        let Some(p) = policy(&mut db).await? else {
            return Ok(None);
        };
        return Ok(Some(p.view(availability(&mut db, &p, now).await?, None)));
    };
    let Some(a) = access(&mut db, id, now).await? else {
        return Ok(None);
    };
    let paid = membership::effective_tier_in(&mut db, id, now).await? != Tier::Free;
    Ok(Some(if paid {
        a.terms.view("paid", None)
    } else if a.state == "eligible" {
        a.terms
            .view(availability(&mut db, &a.terms, now).await?, None)
    } else {
        a.terms.view(a.state, a.end)
    }))
}
pub async fn limits(
    db: &mut SqliteConnection,
    id: TenantId,
    now: i64,
    staging: bool,
) -> Result<Option<Limits>> {
    let Some(a) = access(db, id, now).await? else {
        return Ok(None);
    };
    Ok(Some(match a.state {
        "active" | "transition" => a.terms.limits(),
        // 客户端先上传授权再交接任务。预备期只给上传名额，不能执行或调用模型。
        "eligible" if staging && a.terms.open => Limits {
            tasks: a.terms.tasks,
            credentials: a.terms.accounts,
            ..free()
        },
        _ => free(),
    }))
}
async fn claim(db: &mut SqliteConnection, id: TenantId, digest: &str, now: i64) -> Result<()> {
    if digest.is_empty() {
        return Ok(());
    }
    let r = sqlx::query(
        "INSERT INTO trial_claims(digest,owner,until_at) VALUES(?,?,?)
         ON CONFLICT(digest) DO UPDATE SET owner=excluded.owner,until_at=excluded.until_at
         WHERE trial_claims.owner=excluded.owner OR trial_claims.until_at<=?",
    )
    .bind(digest)
    .bind(id.0)
    .bind(now + 180 * DAY)
    .bind(now)
    .execute(db)
    .await?;
    ensure!(
        r.rows_affected() == 1,
        "该账号已使用过云端体验，请切回本地或开通会员"
    );
    Ok(())
}
// 已激活的账号换绑也要核查，不能通过覆盖已有授权跳过平台资格检查。
pub(crate) async fn on_upload(
    db: &mut SqliteConnection,
    id: TenantId,
    digest: &str,
    mail: &str,
    now: i64,
    adding: bool,
) -> Result<()> {
    let Some(a) = access(db, id, now).await? else {
        return Ok(());
    };
    ensure!(
        matches!(a.state, "eligible" | "active" | "transition"),
        "云端托管权益不可用，请切回本地或开通会员"
    );
    if adding {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credentials WHERE tenant_id=?")
            .bind(id.0)
            .fetch_one(&mut *db)
            .await?;
        ensure!(n < a.terms.accounts, "已达云端账号上限");
    }
    if a.state == "active" {
        claim(db, id, digest, now).await?;
    } else if a.state == "eligible" {
        ensure!(a.terms.open, "新体验暂未开放");
        ensure!(
            availability(db, &a.terms, now).await? != "full",
            "今日云端体验名额已满，请明天再试或继续使用本地任务"
        );
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM trial_claims WHERE digest IN (?,?) AND owner<>? AND until_at>?)"
        ).bind(digest).bind(mail).bind(id.0).bind(now).fetch_one(db).await?;
        ensure!(!taken, "该账号已使用过云端体验，请切回本地或开通会员");
    }
    Ok(())
}

/// 在快照校验后、提交前激活。失败时任务、名额、去重标记随事务一起回滚。
pub async fn activate(
    db: &mut SqliteConnection,
    id: TenantId,
    device: i64,
    now: i64,
) -> Result<()> {
    let Some(a) = access(db, id, now).await? else {
        return Ok(());
    };
    if a.state != "eligible" || membership::effective_tier_in(db, id, now).await? != Tier::Free {
        return Ok(());
    }
    ensure!(a.terms.open, "新体验暂未开放");
    let tasks: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT kind,local_id,connection_local_id,zepp_account_id FROM tasks
         WHERE tenant_id=? AND device_id=? AND executor='cloud'",
    )
    .bind(id.0)
    .bind(device)
    .fetch_all(&mut *db)
    .await?;
    if tasks.is_empty() {
        return Ok(());
    }
    let win = crate::usage::window_in(db, now).await?;
    let slot = sqlx::query(
        "INSERT INTO trial_daily_slots(window_start,activations) VALUES(?,1)
         ON CONFLICT(window_start) DO UPDATE SET activations=activations+1 WHERE activations<?",
    )
    .bind(win.start)
    .bind(a.terms.daily_slots)
    .execute(&mut *db)
    .await?;
    ensure!(
        slot.rows_affected() == 1,
        "今日云端体验名额已满，请明天再试或继续使用本地任务"
    );
    let staged: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT kind,subject,trial_subject,trial_mail FROM credentials
         WHERE tenant_id=? AND device_id=? AND trial_staged_at>?",
    )
    .bind(id.0)
    .bind(device)
    .bind(now - 180 * DAY)
    .fetch_all(&mut *db)
    .await?;
    for (kind, local, connection, zepp) in tasks {
        let (key, subject) =
            crate::credentials::key_for(&kind, connection.as_deref(), &local, zepp.as_deref());
        ensure!(
            staged
                .iter()
                .any(|(k, s, _, mail)| *k == key && *s == subject && mail.is_some()),
            "请先重新上传该任务的授权，再开启云端体验"
        );
    }
    // 一并核验已经暂存的其他账号，避免先上传多份凭据再分次交接绕过防重。
    for (_, _, digest, mail) in staged {
        if let Some(mail) = mail {
            claim(db, id, &mail, now).await?;
        }
        if let Some(d) = digest {
            claim(db, id, &d, now).await?;
        }
    }
    sqlx::query("UPDATE credentials SET trial_subject=NULL,trial_mail=NULL,trial_staged_at=NULL WHERE tenant_id=?")
        .bind(id.0).execute(&mut *db).await?;
    sqlx::query(
        "INSERT INTO cloud_trials(tenant_id,kind,starts_at,ends_at,terms) VALUES(?,'trial',?,?,?)",
    )
    .bind(id.0)
    .bind(now)
    .bind(now + DAY * a.terms.days)
    .bind(serde_json::to_string(&a.terms)?)
    .execute(db)
    .await?;
    Ok(())
}

const CANDIDATES: &str = "SELECT t.id, COUNT(*) AS task_count FROM tenants t
    JOIN tasks k ON k.tenant_id=t.id AND k.executor='cloud'
    WHERE t.is_admin=0 AND t.status='active'
      AND NOT EXISTS(SELECT 1 FROM subscriptions s WHERE s.tenant_id=t.id AND s.status='active'
        AND s.starts_at<=?1 AND s.ends_at>?1 AND s.tier IN ('starter','plus','pro','max'))
      AND NOT EXISTS(SELECT 1 FROM cloud_trials c WHERE c.tenant_id=t.id)
    GROUP BY t.id";

pub async fn configure(pool: &SqlitePool, operator: &str, p: Policy, now: i64) -> Result<()> {
    p.validate()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    ensure!(membership::enabled_in(&mut tx).await?, "请先开启会员功能");
    // 只在第一次切换时冻结过渡名单，修改名额、重启、关闭体验均不延长已有期限。
    if !enabled_in(&mut tx).await? {
        let old = Policy {
            days: 14,
            tasks: 1,
            accounts: 3,
            runs: 30,
            ai: 30,
            ..Policy::default()
        };
        sqlx::query(&format!("INSERT INTO cloud_trials(tenant_id,kind,starts_at,ends_at,terms) SELECT id,'transition',?1,?2,?3 FROM ({CANDIDATES})"))
            .bind(now).bind(now+14*DAY).bind(serde_json::to_string(&old)?).execute(&mut *tx).await?;
    }
    let raw = serde_json::to_string(&p)?;
    sqlx::query("INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind(KEY).bind(&raw).execute(&mut *tx).await?;
    tx.commit().await?;
    crate::audit::record(pool, None, operator, "membership.trial.settings", &raw).await?;
    Ok(())
}

pub async fn report(pool: &SqlitePool, now: i64) -> Result<Value> {
    let mut db = pool.acquire().await?;
    let p = policy(&mut db).await?;
    let (affected_users, affected_tasks): (i64, i64) = if p.is_none() {
        sqlx::query_as(&format!(
            "SELECT COUNT(*), COALESCE(SUM(task_count),0) FROM ({CANDIDATES})"
        ))
        .bind(now)
        .fetch_one(&mut *db)
        .await?
    } else {
        (0, 0)
    };
    let win = crate::usage::window_in(&mut db, now).await?;
    let today = slots_used(&mut db, win.start).await?;
    let (all, active, paid, transition): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER(WHERE kind='trial'),
          COUNT(*) FILTER(WHERE kind='trial' AND ends_at>?1 AND NOT EXISTS(
            SELECT 1 FROM subscriptions s WHERE s.tenant_id=c.tenant_id AND s.status='active'
              AND s.starts_at<=?1 AND s.ends_at>?1)),
          COUNT(*) FILTER(WHERE kind='trial' AND EXISTS(
            SELECT 1 FROM billing_orders b WHERE b.tenant_id=c.tenant_id
              AND b.status='paid' AND b.paid_cents>0 AND b.paid_at>=c.starts_at)),
          COUNT(*) FILTER(WHERE kind='transition' AND ends_at>?1 AND NOT EXISTS(
            SELECT 1 FROM subscriptions s WHERE s.tenant_id=c.tenant_id AND s.status='active'
              AND s.starts_at<=?1 AND s.ends_at>?1))
         FROM cloud_trials c",
    )
    .bind(now)
    .fetch_one(&mut *db)
    .await?;
    let runs:i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cloud_jobs j JOIN cloud_trials t ON t.tenant_id=j.tenant_id
         WHERE t.kind='trial' AND j.started_at>=? AND j.started_at>=t.starts_at AND j.started_at<t.ends_at
           AND NOT EXISTS(SELECT 1 FROM subscriptions s WHERE s.tenant_id=j.tenant_id
             AND s.status='active' AND s.starts_at<=j.started_at AND s.ends_at>j.started_at)"
    ).bind(win.start).fetch_one(&mut *db).await?;
    Ok(
        json!({"enabled":p.is_some(),"policy":p.unwrap_or_default(),"affected_users":affected_users,"affected_tasks":affected_tasks,"total":all,"active":active,"today":today,"paid":paid,"transition":transition,"runs":runs}),
    )
}

pub async fn tick(pool: &SqlitePool, now: i64) -> Result<()> {
    if !enabled(pool).await? {
        return Ok(());
    }
    sqlx::query("DELETE FROM trial_claims WHERE until_at<=?")
        .bind(now)
        .execute(pool)
        .await?;
    sqlx::query(
        "UPDATE credentials SET trial_subject=NULL,trial_mail=NULL,trial_staged_at=NULL
                 WHERE trial_staged_at<=?",
    )
    .bind(now - 180 * DAY)
    .execute(pool)
    .await?;
    let rows:Vec<(i64,i64,String)> = sqlx::query_as(
        "SELECT tenant_id,ends_at,kind FROM cloud_trials c
         WHERE ((notified=0 AND kind='transition') OR (notified<2 AND ends_at<=?1) OR (notified<3 AND ends_at<=?2))
           AND NOT EXISTS(SELECT 1 FROM subscriptions s WHERE s.tenant_id=c.tenant_id
             AND s.status='active' AND s.starts_at<=?2 AND s.ends_at>?2)
           AND EXISTS(SELECT 1 FROM tenants t WHERE t.id=c.tenant_id AND t.is_admin=0 AND t.status='active')
         LIMIT 100"
    ).bind(now+DAY).bind(now).fetch_all(pool).await?;
    for (id, end, kind) in rows {
        let name = if kind == "trial" {
            "云端体验"
        } else {
            "免费托管过渡期"
        };
        let (stage, title) = if end <= now {
            (3, format!("{name}已结束"))
        } else if end <= now + DAY {
            (2, format!("{name}将在 24 小时内结束"))
        } else {
            (1, "云端托管规则调整，原有免费任务享受 14 天过渡期".into())
        };
        let body = format!(
            "{name}截止于 {}。到期暂停云端任务，你可以开通会员或切回本地继续执行。不会自动扣款。",
            crate::bjtime::fmt_short(end)
        );
        crate::notices::create(
            pool,
            id,
            "membership",
            &format!("trial:{end}:{stage}"),
            &title,
            &body,
            now,
        )
        .await?;
        sqlx::query("UPDATE cloud_trials SET notified=MAX(notified,?) WHERE tenant_id=?")
            .bind(stage)
            .bind(id)
            .execute(pool)
            .await?;
    }
    // 支付入账后的后台补偿覆盖重启与重复回调，奖励由推荐关系事务保证幂等。
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT r.invitee_id FROM membership_referrals r WHERE r.status='pending'
         AND EXISTS(SELECT 1 FROM billing_orders b WHERE b.tenant_id=r.invitee_id
            AND b.status='paid' AND b.paid_at>=r.created_at AND b.paid_cents>0)
         ORDER BY r.id LIMIT 50",
    )
    .fetch_all(pool)
    .await?;
    for id in ids {
        crate::membership_referral::achieve(pool, TenantId(id), "purchase", now).await?;
    }
    sqlx::query(
        "UPDATE membership_referrals SET risk_status='refund_review',risk_reason='奖励对应订单已退款',updated_at=?
         WHERE achievement_by='purchase' AND reward_status='granted' AND risk_status='clean'
           AND EXISTS(SELECT 1 FROM billing_orders b WHERE b.order_no=membership_referrals.reward_order_no
             AND b.tenant_id=membership_referrals.invitee_id AND b.status='refunded')"
    ).bind(now).execute(pool).await?;
    Ok(())
}
