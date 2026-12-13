//! `/metrics`：Prometheus 文本格式的聚合数字。
//!
//! 只给计数，不带邮箱、域名以外的任何业务内容。但「有多少租户、多少设备、多少
//! 凭据、失败率多高」本身也是经营信息 —— 公网裸奔等于把家底贴在门上。所以：
//!
//! - 配了 `TIMERBOX_METRICS_TOKEN` 就必须带 `Authorization: Bearer <token>`；
//! - **没配就当作没有这个端点**（404），而不是「没配就放行」。没有默认密码的
//!   端点才是安全的端点：漏配一次不该等于公开一次。
//!
//! 比对用定长比较：`==` 会在第一个不同的字符上提前返回，攻击者能靠响应耗时
//! 一个字符一个字符地猜。这类端点通常只暴露在内网，但成本只有几行代码。

use crate::state::AppState;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(expected) = state.config.metrics_token.as_deref() else {
        // 没配就是不提供。回 404 而不是 401：401 等于告诉外面「这里有个端点」。
        return StatusCode::NOT_FOUND.into_response();
    };
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !constant_time_eq(given.trim(), expected) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "unauthorized\n",
        )
            .into_response();
    }

    let text = match collect(&state.pool).await {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("读取指标失败: {e:#}");
            "metrics unavailable\n".to_string()
        }
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        text,
    )
        .into_response()
}

/// 定长比较：长度不同直接 false，否则把差异按位或到同一个字节上再判断。
///
/// 长度本身会泄露，但 token 长度不是秘密；泄露「前 12 位猜对了」才是问题。
fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn collect(pool: &sqlx::SqlitePool) -> anyhow::Result<String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    let single = |sql: &'static str| {
        let pool = pool.clone();
        async move { sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await }
    };
    for (name, sql) in [
        ("timerbox_tenants", "SELECT COUNT(*) FROM tenants"),
        ("timerbox_devices", "SELECT COUNT(*) FROM devices"),
        ("timerbox_credentials", "SELECT COUNT(*) FROM credentials"),
        ("timerbox_tasks", "SELECT COUNT(*) FROM tasks"),
    ] {
        if let Ok(n) = single(sql).await {
            let _ = writeln!(out, "{name} {n}");
        }
    }
    for (metric, table) in [("timerbox_runs", "runs")] {
        let rows: Vec<(String, i64)> = sqlx::query_as(&format!(
            "SELECT outcome AS k, COUNT(*) FROM {table} GROUP BY outcome"
        ))
        .fetch_all(pool)
        .await?;
        for (k, n) in rows {
            let _ = writeln!(out, "{metric}_total{{outcome=\"{k}\"}} {n}");
        }
    }
    for (metric, table) in [
        ("timerbox_jobs", "cloud_jobs"),
        ("timerbox_notifications", "notifications"),
    ] {
        let rows: Vec<(String, i64)> = sqlx::query_as(&format!(
            "SELECT status AS k, COUNT(*) FROM {table} GROUP BY status"
        ))
        .fetch_all(pool)
        .await?;
        for (k, n) in rows {
            let _ = writeln!(out, "{metric}{{status=\"{k}\"}} {n}");
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::constant_time_eq;

    #[test]
    fn only_an_exact_match_passes() {
        assert!(constant_time_eq("s3cret-token", "s3cret-token"));
        assert!(!constant_time_eq("s3cret-token", "s3cret-tokeX"));
        // 前缀相同也必须拒：这是 `==` 与定长比较最容易分叉的地方
        assert!(!constant_time_eq("s3cret-token", "s3cret"));
        assert!(!constant_time_eq("", "x"));
        assert!(constant_time_eq("", ""));
    }
}
