//! 无账号安装统计。计数仅供观察趋势，不参与权益判断。
use crate::{
    bjtime,
    install_event::{InstallEvent, Login},
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{Datelike, Duration, NaiveDate};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

fn valid(e: &InstallEvent, today: NaiveDate) -> bool {
    let Ok(day) = e.day.parse::<NaiveDate>() else {
        return false;
    };
    if day.to_string() != e.day || day > today || day < today - Duration::days(2) {
        return false;
    }
    if !uuid::Uuid::parse_str(&e.batch)
        .is_ok_and(|v| v.get_version_num() == 4 && v.to_string() == e.batch)
    {
        return false;
    }
    match (&e.first, e.previous) {
        (Some(f), None) => {
            matches!(f.platform.as_str(), "windows" | "macos" | "linux")
                && f.version.split('.').count() == 3
                && f.version
                    .split('.')
                    .all(|s| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()))
        }
        (None, Some(p)) => e.login > p || (e.login == p && e.automatic),
        _ => false,
    }
}

pub async fn receive(State(state): State<AppState>, Json(e): Json<InstallEvent>) -> StatusCode {
    if !state.install_counts {
        return StatusCode::NOT_FOUND;
    }
    let now = chrono::Utc::now().timestamp();
    // 单机写入有上限，按整站限流，不保留访客地址。
    if !state.install_limit.allow("all", now) {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    if !valid(&e, bjtime::today()) {
        return StatusCode::BAD_REQUEST;
    }
    match tokio::time::timeout(std::time::Duration::from_secs(2), async {
        // 相同整点的流量只能占用一个连接，给调度器和业务请求留出连接池。
        let _writer = state.install_writer.lock().await;
        record(&state.pool, &e, now).await
    })
    .await
    {
        Ok(Ok(true)) => StatusCode::NO_CONTENT,
        Ok(Ok(false)) => StatusCode::CONFLICT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

async fn record(pool: &SqlitePool, e: &InstallEvent, now: i64) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let inserted =
        sqlx::query("INSERT OR IGNORE INTO install_receipts(digest,expires_at) VALUES(?,?)")
            .bind(Sha256::digest(e.batch.as_bytes()).to_vec())
            .bind(now + 72 * 3600)
            .execute(&mut *tx)
            .await?;
    if inserted.rows_affected() == 0 {
        tx.commit().await?;
        return Ok(true);
    }
    let delta = |kind| i64::from(e.login == kind) - i64::from(e.previous == Some(kind));
    let signed = delta(Login::Signed);
    let unknown = delta(Login::Unknown);
    if let Some(f) = &e.first {
        sqlx::query("INSERT INTO install_days(day,active,signed,unknown,automatic,new_week,new_month) VALUES(?,1,?,?,?,?,?)
          ON CONFLICT(day) DO UPDATE SET active=active+1,signed=signed+excluded.signed,unknown=unknown+excluded.unknown,
          automatic=automatic+excluded.automatic,new_week=new_week+excluded.new_week,new_month=new_month+excluded.new_month")
            .bind(&e.day).bind(signed).bind(unknown).bind(e.automatic).bind(f.week).bind(f.month).execute(&mut *tx).await?;
        for (dimension, label) in [("platform", &f.platform), ("version", &f.version)] {
            sqlx::query("INSERT INTO install_distribution(day,dimension,label,total) VALUES(?,?,?,1) ON CONFLICT(day,dimension,label) DO UPDATE SET total=total+1")
                .bind(&e.day).bind(dimension).bind(label).execute(&mut *tx).await?;
        }
    } else {
        // 客户端只在前一批确认后发送变化。状态只向已登录推进，不能扣成负数。
        let updated = sqlx::query(
            "UPDATE install_days SET signed=signed+?,unknown=unknown+?,automatic=automatic+?
           WHERE day=? AND signed+?+unknown+?<=active AND unknown+?>=0 AND automatic+?<=active",
        )
        .bind(signed)
        .bind(unknown)
        .bind(e.automatic)
        .bind(&e.day)
        .bind(signed)
        .bind(unknown)
        .bind(unknown)
        .bind(e.automatic)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(false);
        }
    }
    tx.commit().await?;
    Ok(true)
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallSummary {
    pub enabled: bool,
    pub active: i64,
    pub guest: i64,
    pub unknown: i64,
    pub automatic: i64,
    pub ratio: String,
    pub week: i64,
    pub month: i64,
    pub days: Vec<Point>,
    pub platforms: String,
    pub versions: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct Point {
    pub day: String,
    pub active: i64,
    pub height: i64,
}

pub async fn summary(pool: &SqlitePool, enabled: bool) -> Result<InstallSummary, sqlx::Error> {
    let today = bjtime::today();
    let week = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
    let month = today.with_day(1).unwrap();
    let start = today - Duration::days(29);
    let rows=sqlx::query_as::<_,(String,i64,i64,i64,i64,i64,i64)>("SELECT day,active,signed,unknown,automatic,new_week,new_month FROM install_days WHERE day BETWEEN ? AND ? ORDER BY day")
        .bind(start.min(month).to_string()).bind(today.to_string()).fetch_all(pool).await?;
    let mut summary = InstallSummary {
        enabled,
        active: 0,
        guest: 0,
        unknown: 0,
        automatic: 0,
        ratio: "—".into(),
        week: 0,
        month: 0,
        days: vec![],
        platforms: String::new(),
        versions: String::new(),
    };
    let peak = rows
        .iter()
        .filter(|r| r.0 >= start.to_string())
        .map(|r| r.1)
        .max()
        .unwrap_or(1)
        .max(1);
    for (day, active, signed, unknown, automatic, w, m) in rows {
        if day >= week.to_string() {
            summary.week += w;
        }
        if day >= month.to_string() {
            summary.month += m;
        }
        if day == today.to_string() {
            summary.active = active;
            summary.guest = active - signed - unknown;
            summary.unknown = unknown;
            summary.automatic = automatic;
            if active > unknown {
                summary.ratio = format!("{:.1}%", 100. * signed as f64 / (active - unknown) as f64);
            }
        }
        if day >= start.to_string() {
            summary.days.push(Point {
                day,
                active,
                height: (100 * active / peak).max(2),
            });
        }
    }
    // 补齐自然日，缺测用零高度展示，不能把有上报的 7 天当作最近 7 天。
    let mut points = summary.days.into_iter().peekable();
    summary.days = (0..30)
        .map(|i| {
            let day = (start + Duration::days(i)).to_string();
            points.next_if(|p| p.day == day).unwrap_or(Point {
                day,
                active: 0,
                height: 0,
            })
        })
        .collect();
    for (dimension, target) in [
        ("platform", &mut summary.platforms),
        ("version", &mut summary.versions),
    ] {
        let entries=sqlx::query_as::<_,(String,i64)>("SELECT label,total FROM install_distribution WHERE day=? AND dimension=? ORDER BY total DESC,label LIMIT 8")
            .bind(today.to_string()).bind(dimension).fetch_all(pool).await?;
        *target = entries
            .iter()
            .map(|(name, n)| format!("{name} {n}"))
            .collect::<Vec<_>>()
            .join(" · ");
    }
    Ok(summary)
}
