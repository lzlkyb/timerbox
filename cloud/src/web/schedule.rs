use super::{AppState, Auth, Csrf, Router, State, StatusCode, post};
use axum::{Json, extract::rejection::JsonRejection, response::Response};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/web/schedule", post(save))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    _csrf: String,
    device: i64,
    task: String,
    #[serde(default)]
    times: Vec<String>,
    #[serde(default)]
    weekdays: Vec<u8>,
    expected: i64,
    #[serde(default)]
    reset: bool,
}

type Error = (StatusCode, Json<Value>);

fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"error": message})))
}

fn internal(e: impl std::fmt::Display) -> Error {
    tracing::error!("网页改时失败: {e}");
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "保存排期失败，请稍后重试",
    )
}

fn valid_time(time: &str) -> bool {
    matches!(
        time.as_bytes(),
        [b'0'..=b'1', b'0'..=b'9', b':', b'0'..=b'5', b'0'..=b'9']
            | [b'2', b'0'..=b'3', b':', b'0'..=b'5', b'0'..=b'9']
    )
}

async fn save(
    State(state): State<AppState>,
    auth: Result<Auth, Response>,
    csrf: Result<Csrf, StatusCode>,
    body: Result<Json<Edit>, JsonRejection>,
) -> Result<Json<Value>, Error> {
    let auth = auth.map_err(|res| {
        if res.status().is_redirection() {
            error(StatusCode::UNAUTHORIZED, "请重新登录")
        } else {
            internal(res.status())
        }
    })?;
    let Json(mut edit) = body.map_err(|_| error(StatusCode::BAD_REQUEST, "排期参数格式不正确"))?;
    if !matches!(csrf, Ok(Csrf(token)) if !token.is_empty() && token == edit._csrf) {
        return Err(error(StatusCode::FORBIDDEN, "页面验证失败，请刷新后重试"));
    }
    if !edit.reset {
        if edit.times.is_empty() || !edit.times.iter().all(|time| valid_time(time)) {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "请填写有效的执行时点，如 08:30",
            ));
        }
        if edit.weekdays.is_empty() || edit.weekdays.iter().any(|&day| day > 6) {
            return Err(error(StatusCode::BAD_REQUEST, "请至少选择一个有效星期"));
        }
        edit.times.sort_unstable();
        edit.times.dedup();
        edit.weekdays.sort_unstable();
        edit.weekdays.dedup();
    }

    // 与快照串行，读到的版本、来源和生效排期必须来自同一份任务。
    let mut tx = state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let (id, version, current, source): (i64, i64, String, Option<String>) = sqlx::query_as(
        "SELECT id, schedule_version, schedule_json, web_source_schedule FROM tasks
         WHERE tenant_id=? AND device_id=? AND local_id=? AND executor='cloud' AND cloud_capable=1",
    )
    .bind(auth.tenant.0)
    .bind(edit.device)
    .bind(&edit.task)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| error(StatusCode::NOT_FOUND, "未找到可改时的云端任务"))?;
    if edit.expected != version {
        return Err(error(StatusCode::CONFLICT, "任务已更新，请刷新后重试"));
    }

    let original = source.as_deref().unwrap_or(&current);
    let client: Value = serde_json::from_str(original).map_err(internal)?;
    let mut schedule = client.clone();
    if !edit.reset {
        schedule["times"] = json!(edit.times);
        schedule["weekdays"] = json!(edit.weekdays);
    }
    let overridden =
        crate::device::schedule_timing(&schedule) != crate::device::schedule_timing(&client);
    if !overridden {
        schedule = client;
    }
    let encoded = schedule.to_string();
    if encoded != current {
        // 0015 会删除未开始的作业，先归还这些作业的预留额度，已启动的尝试仍计费。
        sqlx::query(
            "UPDATE cloud_usage_reservations SET released_at=? WHERE tenant_id=? AND released_at IS NULL
             AND job_id IN (SELECT id FROM cloud_jobs WHERE tenant_id=? AND device_id=?
             AND task_local_id=? AND status='queued' AND attempts=0 AND started_at IS NULL)",
        )
        .bind(chrono::Utc::now().timestamp())
        .bind(auth.tenant.0).bind(auth.tenant.0).bind(edit.device).bind(&edit.task)
        .execute(&mut *tx).await.map_err(internal)?;
    }
    // 不改客户端 updated_at。0015 的触发器负责撤销旧排队作业、重排和递增版本。
    sqlx::query("UPDATE tasks SET schedule_json=?, web_source_schedule=? WHERE id=?")
        .bind(encoded)
        .bind(overridden.then_some(original))
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let version: i64 = sqlx::query_scalar("SELECT schedule_version FROM tasks WHERE id=?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    state.scheduler_wake.notify_one();
    Ok(Json(
        json!({"ok": true, "schedule": {"times":schedule["times"],"weekdays":schedule["weekdays"]}, "schedule_version": version, "overridden": overridden}),
    ))
}
