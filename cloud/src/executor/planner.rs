use super::{new_id, time_minutes};
use crate::quota;
use anyhow::Result;
use chrono::{DateTime, Datelike, Days, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use rand::Rng;
use serde_json::Value;
use sqlx::{SqliteConnection, SqlitePool};

const BATCH: usize = 64;

#[derive(sqlx::FromRow)]
struct Task {
    id: i64,
    tenant_id: i64,
    device_id: i64,
    local_id: String,
    kind: String,
    schedule_json: String,
    timezone: String,
    schedule_version: i64,
    next_run_at: i64,
    resume_after: i64,
    active: bool,
}

pub(super) async fn seed_due_jobs(pool: &SqlitePool) -> Result<()> {
    while seed_batch(pool).await? == BATCH {}
    Ok(())
}

pub(super) async fn seed_batch(pool: &SqlitePool) -> Result<usize> {
    seed_at(pool, Utc::now()).await
}

async fn seed_at(pool: &SqlitePool, now: DateTime<Utc>) -> Result<usize> {
    // 先取写锁再读版本与配额，避免读事务升级失败，同批后续任务也能看到已用名额。
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let tasks = sqlx::query_as::<_, Task>(
        "SELECT t.id, t.tenant_id, t.device_id, t.local_id, t.kind, t.schedule_json, \
                t.timezone, t.schedule_version, t.next_run_at, t.resume_after, a.status = 'active' AS active \
         FROM tasks AS t JOIN tenants AS a ON a.id = t.tenant_id \
         WHERE t.executor = 'cloud' AND t.enabled = 1 AND t.paused = 0 AND t.device_id IS NOT NULL \
           AND t.next_run_at <= ? ORDER BY t.next_run_at, t.id LIMIT ?",
    )
    .bind(now.timestamp())
    .bind(BATCH as i64)
    .fetch_all(&mut *tx)
    .await?;
    for task in &tasks {
        let next = match serde_json::from_str::<Value>(&task.schedule_json) {
            Ok(schedule) if task.active => advance(&mut tx, task, &schedule, now).await?,
            Ok(_) => {
                tracing::info!(
                    "清除排期：租户不可用 tenant={} task={}",
                    task.tenant_id,
                    task.local_id
                );
                None
            }
            Err(e) => {
                tracing::warn!(
                    "清除排期：计划解析失败 tenant={} task={}: {e}",
                    task.tenant_id,
                    task.local_id
                );
                None
            }
        };
        sqlx::query("UPDATE tasks SET next_run_at = ? WHERE id = ? AND schedule_version = ?")
            .bind(next)
            .bind(task.id)
            .bind(task.schedule_version)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(tasks.len())
}

struct Slot {
    minute: u32,
    at: i64,
    latest_delay: i64,
}

impl Slot {
    fn fire_at(&self, jitter: i64) -> i64 {
        self.at + 60 * rand::thread_rng().gen_range(0..=jitter.min(self.latest_delay))
    }
}

// 夏令时跳过不存在的分钟，重复分钟只取首次。延迟不能吞掉下一点或跨业务日。
fn slots(day: NaiveDate, tz: Tz, times: &[u32]) -> Vec<Slot> {
    let mut result = Vec::new();
    for &minute in times {
        let Some(local) = day.and_hms_opt(minute / 60, minute % 60, 0) else {
            continue;
        };
        let Some(dt) = tz.from_local_datetime(&local).earliest() else {
            continue;
        };
        result.push(Slot {
            minute,
            at: dt.timestamp(),
            latest_delay: i64::from(1439 - minute),
        });
    }
    for i in 1..result.len() {
        let room = (result[i].at - result[i - 1].at) / 60 - 1;
        result[i - 1].latest_delay = result[i - 1].latest_delay.min(room.max(0));
    }
    result
}

async fn advance(
    db: &mut SqliteConnection,
    task: &Task,
    schedule: &Value,
    now: DateTime<Utc>,
) -> Result<Option<i64>> {
    let tz: Tz = task.timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    let today = now.with_timezone(&tz).date_naive();
    let now = now.timestamp();
    let mut times = time_minutes(schedule);
    times.sort_unstable();
    times.dedup();
    if times.is_empty() {
        return Ok(None);
    }
    let weekdays: Vec<_> = schedule["weekdays"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    let jitter = schedule["jitter_mins"].as_u64().unwrap_or(0).min(120) as i64;
    // 配额重置可能在任务当地的日内，不能直接跳到任务的下一天。
    let mut next_allowed = now + 1;
    // 每周一次的时点若正好落在夏令时缺口，还需再找一周。
    for offset in 0..=14 {
        let day = today + Days::new(offset);
        if !weekdays.is_empty()
            && !weekdays.contains(&u64::from(day.weekday().num_days_from_sunday()))
        {
            continue;
        }
        let points = slots(day, tz, &times);
        let passed = points.partition_point(|p| p.at <= now);
        // 恢复权益后只补真正错过的后续时点，暂停期间的时点不进入队列。
        'due: {
            let Some(slot) = points[..passed].last().filter(|p| p.at > task.resume_after) else {
                break 'due;
            };
            // 只补今天最近一点。持久化的触发时间若早于它，说明停机期间又错过了时点。
            let catch_up = task.next_run_at < slot.at;
            let fire = if task.next_run_at >= slot.at {
                task.next_run_at
            } else {
                slot.fire_at(jitter)
            };
            if fire > now {
                return Ok(Some(fire));
            }
            // 额度按租户统一计量时区核算（方案 §4.2），与任务的调度时区无关
            let tenant = crate::models::TenantId(task.tenant_id);
            let win = quota::usage_window_in(db, now).await?;
            let used = quota::usage_used_in(db, tenant, &win).await?;
            let limit = quota::effective_limits_in(db, tenant, now)
                .await?
                .cloud_runs;
            if used >= limit {
                tracing::warn!(
                    "今日云端执行次数已用完（{used}/{limit}），跳过 tenant={} task={} day={} slot={}",
                    task.tenant_id,
                    task.local_id,
                    day,
                    slot.minute
                );
                next_allowed = win.end;
                break 'due;
            }
            let job_id = new_id();
            // 手动只覆盖当时已到点的计划。旧作业可能没有 created_at，也没有原始 slot。
            let inserted = sqlx::query(
                "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
                     slot, schedule_version, scheduled_at, run_at, updated_at, created_at) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?10 \
                 WHERE NOT EXISTS (SELECT 1 FROM cloud_jobs WHERE tenant_id = ?2 AND device_id = ?3 \
                     AND task_local_id = ?4 AND business_day = ?6 AND slot = -1 \
                     AND (created_at >= ?11 OR (created_at = 0 AND ?12))) \
                 ON CONFLICT(tenant_id, device_id, task_local_id, business_day, slot) DO NOTHING",
            )
            .bind(&job_id).bind(task.tenant_id).bind(task.device_id).bind(&task.local_id)
            .bind(&task.kind).bind(day.to_string()).bind(slot.minute as i64)
            .bind(task.schedule_version).bind(fire).bind(now).bind(slot.at).bind(passed == 1)
            .execute(&mut *db).await?.rows_affected();
            if inserted == 1 {
                quota::usage_reserve(db, tenant, &job_id, &win, now).await?;
                tracing::info!(
                    "创建云端作业 tenant={} device={} task={} day={} slot={} scheduled_at={} now={} catch_up={}",
                    task.tenant_id,
                    task.device_id,
                    task.local_id,
                    day,
                    slot.minute,
                    fire,
                    now,
                    catch_up
                );
            } else {
                // 时点已被占用（并发/手动覆盖/历史 handoff）：当前行若是本时点的实际作业，
                // 补一次幂等预留（唯一约束保证已预留过的不重复占用）；handoff 不计额度。
                let occupied: Option<String> = sqlx::query_scalar(
                    "SELECT trigger FROM cloud_jobs WHERE tenant_id = ? AND device_id = ? \
                     AND task_local_id = ? AND business_day = ? AND slot = ?",
                )
                .bind(task.tenant_id)
                .bind(task.device_id)
                .bind(&task.local_id)
                .bind(day.to_string())
                .bind(slot.minute as i64)
                .fetch_optional(&mut *db)
                .await?;
                if !matches!(occupied.as_deref(), None | Some("handoff")) {
                    let existing_id: Option<String> = sqlx::query_scalar(
                        "SELECT id FROM cloud_jobs WHERE tenant_id = ? AND device_id = ? \
                         AND task_local_id = ? AND business_day = ? AND slot = ?",
                    )
                    .bind(task.tenant_id)
                    .bind(task.device_id)
                    .bind(&task.local_id)
                    .bind(day.to_string())
                    .bind(slot.minute as i64)
                    .fetch_optional(&mut *db)
                    .await?;
                    if let Some(existing_id) = existing_id {
                        quota::usage_reserve(db, tenant, &existing_id, &win, now).await?;
                    }
                }
                match occupied.as_deref() {
                    Some("handoff") => tracing::info!(
                        "不补跑：客户端已本地执行 tenant={} task={} day={} slot={}",
                        task.tenant_id,
                        task.local_id,
                        day,
                        slot.minute
                    ),
                    Some(trigger) => tracing::info!(
                        "不补跑：该时点已有作业 trigger={trigger} tenant={} task={} day={} slot={}",
                        task.tenant_id,
                        task.local_id,
                        day,
                        slot.minute
                    ),
                    None => tracing::info!(
                        "不补跑：该时点已手动触发过 tenant={} task={} day={} slot={}",
                        task.tenant_id,
                        task.local_id,
                        day,
                        slot.minute
                    ),
                }
            }
            if inserted == 1 && used + 1 == limit {
                next_allowed = win.end;
            }
        }
        if let Some(next) = points[passed..].iter().find(|p| p.at >= next_allowed) {
            return Ok(Some(next.fire_at(jitter)));
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "planner_tests.rs"]
mod tests;
