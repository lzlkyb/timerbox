use super::*;

pub(super) async fn api_me(auth: Auth) -> impl IntoResponse {
    axum::Json(Me {
        tenant_id: auth.tenant.0,
        email: auth.email,
        is_admin: auth.is_admin,
    })
}

pub(super) async fn api_tasks(
    State(state): State<AppState>,
    auth: Auth,
) -> Result<axum::Json<Vec<TaskJson>>, AppError> {
    let repo = TenantRepo::new(&state.pool, auth.tenant);
    let tasks = repo.tasks().await?;
    Ok(axum::Json(
        tasks
            .into_iter()
            .map(|t| TaskJson {
                local_id: t.local_id,
                kind: t.kind,
                name: t.name,
                executor: t.executor,
                enabled: t.enabled,
                updated_at: t.updated_at,
            })
            .collect(),
    ))
}

pub(super) async fn api_runs(
    State(state): State<AppState>,
    auth: Auth,
    Query(q): Query<LimitQuery>,
) -> Result<axum::Json<Vec<RunJson>>, AppError> {
    let repo = TenantRepo::new(&state.pool, auth.tenant);
    let runs = repo.runs(q.limit.unwrap_or(50)).await?;
    Ok(axum::Json(
        runs.into_iter()
            .map(|r| RunJson {
                id: r.id,
                task_local_id: r.task_local_id,
                site: r.site,
                account: r.account,
                business_day: r.business_day,
                outcome: r.outcome,
                detail: r.detail,
                trigger: r.trigger,
                created_at: r.created_at,
                balance: crate::executor::balance_text(r.balance_json.as_deref()),
            })
            .collect(),
    ))
}

// ---------- 设备：配对、快照、心跳、命令 ----------

pub(super) async fn api_meta() -> impl IntoResponse {
    axum::Json(json!({
        "service": "timerbox-cloud",
        "version": env!("CARGO_PKG_VERSION"),
        "api_version": 1,
        "snapshot_schema": 2,
        "registration": "invite",
    }))
}
