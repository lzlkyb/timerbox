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
                paused: t.paused,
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

pub(super) async fn api_meta(State(state): State<AppState>) -> impl IntoResponse {
    let mut meta = crate::version::metadata();
    meta["agentrouter_claim"] = json!(true);
    // 桌面端据此决定能否把 MiniMax Code 任务切到云端执行；旧服务端没有此字段，按不支持处理。
    meta["minimax"] = json!(true);
    // 桌面端据此决定能否把魔搭任务切到云端执行；旧服务端没有此字段，按不支持处理。
    meta["modelscope"] = json!(true);
    // 桌面端据此决定要不要显示「注册新账号」；旧服务端没有 register_open，按关闭处理。
    let mode = crate::settings::registration_mode(&state.pool, &state.config.registration_default)
        .await
        .unwrap_or_else(|_| "invite".to_string());
    meta["registration"] = json!(mode);
    meta["register_open"] = json!(mode == "open");
    // 桌面端据此决定是否展示会员中心（旧服务端没有这个字段，按不支持处理）。
    meta["membership"] = json!(true);
    // 会员开关当前状态（方案 §3.1）：桌面端据此展示对应口径的免费额度与注册福利说明；
    // 旧服务端没有此字段，按关闭处理（沿用旧免费额度 10 个任务）。
    meta["membership_enabled"] = json!(
        crate::membership::enabled(&state.pool)
            .await
            .unwrap_or(false)
    );
    if let Ok(Some(v)) = crate::trial::view(&state.pool, None, chrono::Utc::now().timestamp()).await
    {
        meta["trial"] = v;
    }
    // 桌面端据此决定能否把 AI 管家的模型请求交给云端转发；没配上游密钥的云端没有这个字段。
    if let Some(upstream) = state.config.ai.as_ref() {
        meta["ai"] = json!({ "model": upstream.model(), "dailyLimit": upstream.daily_limit() });
    }
    axum::Json(meta)
}
