//! 会员中心「累计成果」（方案 §9.3）：今日云端完成数、累计成功数、托管任务数、连续正常运行天数。
//!
//! 只统计真实的云端运行记录（`runs`），不做任何换算或虚构时长：
//! - 成功：`outcome IN ('checked-in','already-checked-in','success','checked')`；
//! - 今日：按租户统一计量时区当前窗口（`usage::window`）的起止；
//! - 托管任务数：`tasks.executor = 'cloud'`；
//! - 连续正常运行天数：从今天（今天还没有成功记录则从昨天）往回数，连续每个自然日
//!   至少有 1 条成功记录的天数；最多回看 366 天；没有托管任务时为 0。

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::models::TenantId;

/// 视为「成功完成」的运行结果编码。
pub const SUCCESS_OUTCOMES: [&str; 4] = ["checked-in", "already-checked-in", "success", "checked"];

const MAX_STREAK_LOOKBACK_DAYS: i64 = 366;

#[cfg(test)]
fn is_success(outcome: &str) -> bool {
    SUCCESS_OUTCOMES.contains(&outcome)
}

/// 某租户的累计成果（方案 §9.3）。
pub async fn for_tenant(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<Value> {
    let win = crate::usage::window(pool, now).await?;
    let zone = win.timezone.clone();
    let hosted_tasks: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND executor = 'cloud'")
            .bind(tenant.0)
            .fetch_one(pool)
            .await
            .unwrap_or(0);

    // 今日完成数：当前计量窗口内的成功运行记录
    let today_done: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runs WHERE tenant_id = ? AND created_at >= ? AND created_at < ? \
         AND outcome IN ('checked-in','already-checked-in','success','checked')",
    )
    .bind(tenant.0)
    .bind(win.start)
    .bind(win.end)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    // 累计成功数
    let total_success: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runs WHERE tenant_id = ? \
         AND outcome IN ('checked-in','already-checked-in','success','checked')",
    )
    .bind(tenant.0)
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    // 连续正常运行天数：回看最近 366 天的成功记录时间戳，按租户时区折算自然日
    let streak_days = if hosted_tasks == 0 {
        0
    } else {
        let since = now - MAX_STREAK_LOOKBACK_DAYS * 86_400;
        let stamps: Vec<i64> = sqlx::query_scalar(
            "SELECT created_at FROM runs WHERE tenant_id = ? AND created_at >= ? \
             AND outcome IN ('checked-in','already-checked-in','success','checked')",
        )
        .bind(tenant.0)
        .bind(since)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        streak_from(&stamps, &zone, now)
    };

    Ok(json!({
        "today_done": today_done,
        "total_success": total_success,
        "hosted_tasks": hosted_tasks,
        "streak_days": streak_days,
        "timezone": zone,
    }))
}

/// 自然日序号（自 1970-01-01 起，按给定时区的当地日历日）。
fn local_day_number(ts: i64, tz: &str) -> Option<i64> {
    use chrono::Datelike;
    let tz: chrono_tz::Tz = tz.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    let dt = chrono::DateTime::from_timestamp(ts, 0)?.with_timezone(&tz);
    Some(i64::from(dt.date_naive().num_days_from_ce()))
}

/// 给定成功时间戳集合，计算连续天数：今天有记录则从今天开始数，否则从昨天开始数。
fn streak_from(stamps: &[i64], tz: &str, now: i64) -> i64 {
    let Some(mut day) = local_day_number(now, tz) else {
        return 0;
    };
    let mut days: std::collections::BTreeSet<i64> = std::collections::BTreeSet::new();
    for ts in stamps {
        if *ts > now {
            continue;
        }
        if let Some(d) = local_day_number(*ts, tz) {
            days.insert(d);
        }
    }
    if !days.contains(&day) {
        // 今天还没成功记录：从昨天开始数（今天还没结束，不打断连续）
        day -= 1;
    }
    let mut streak = 0_i64;
    while days.contains(&day) && streak < MAX_STREAK_LOOKBACK_DAYS {
        streak += 1;
        day -= 1;
    }
    streak
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_outcome_set_is_stable() {
        assert!(is_success("checked-in"));
        assert!(is_success("already-checked-in"));
        assert!(!is_success("failed"));
        assert!(!is_success("skipped"));
        assert!(!is_success("needs-auth"));
    }

    #[test]
    fn streak_counts_consecutive_days_and_tolerates_today_pending() {
        // 2026-12-20 12:00 +08:00
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(4, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp();
        let d = 86_400;
        // 12-18, 12-19, 12-20 各一条 → 3 天
        let stamps = vec![now - 2 * d, now - d, now - 60];
        assert_eq!(streak_from(&stamps, "Asia/Shanghai", now), 3);
        // 今天还没有记录，但昨天、前天有 → 连续 2 天（不从 0 开始）
        let stamps = vec![now - 2 * d, now - d - 60];
        assert_eq!(streak_from(&stamps, "Asia/Shanghai", now), 2);
        // 中间断了一天 → 只算最近一段
        let stamps = vec![now - 3 * d, now - d, now - 60];
        assert_eq!(streak_from(&stamps, "Asia/Shanghai", now), 2);
        // 只有一条 10 天前的 → 0
        assert_eq!(streak_from(&[now - 10 * d], "Asia/Shanghai", now), 0);
        assert_eq!(streak_from(&[], "Asia/Shanghai", now), 0);
        // 同一天多条去重
        assert_eq!(
            streak_from(
                &[now - d, now - d - 100, now - d - 200],
                "Asia/Shanghai",
                now
            ),
            1
        );
    }
}
