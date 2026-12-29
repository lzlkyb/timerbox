use super::*;

pub(super) fn device_unauthorized(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({ "error": msg })),
    )
        .into_response()
}

pub(super) async fn devices_page(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
) -> Result<Response, AppError> {
    render_devices(&state, &auth, csrf, String::new(), String::new()).await
}

pub(super) async fn devices_new_code(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, notice("页面已过期，请刷新后重试")).into_response());
    }
    let code = device::new_pairing_code(&state.pool, auth.tenant).await?;
    render_devices(&state, &auth, csrf, code, String::new()).await
}

pub(super) async fn devices_revoke(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(id): Path<i64>,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, notice("页面已过期，请刷新后重试")).into_response());
    }
    let done = device::revoke(&state.pool, auth.tenant, id, &auth.email).await?;
    if done {
        tracing::info!("租户 {} 吊销了设备 {id}", auth.email);
    }
    Ok(Redirect::to("/devices").into_response())
}

pub(super) async fn trigger_task(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<TriggerForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, notice("页面已过期，请刷新后重试")).into_response());
    }
    let Some((executor, name)) =
        device::task_device(&state.pool, auth.tenant, form.device, &form.task).await?
    else {
        return Ok((StatusCode::NOT_FOUND, notice("这台设备上没有这个任务")).into_response());
    };
    if executor == "cloud" {
        let msg = match crate::executor::trigger(&state.pool, auth.tenant, form.device, &form.task)
            .await?
        {
            crate::executor::Trigger::Queued => {
                state.scheduler_wake.notify_one();
                "已排进云端队列"
            }
            crate::executor::Trigger::AlreadyQueued => "今天的作业已经在队列里了",
            crate::executor::Trigger::AlreadyDone => "今天已经执行过",
            crate::executor::Trigger::QuotaFull => "今天的云端执行次数已用完（套餐配额）",
            crate::executor::Trigger::NotCloud => "这台设备上没有这个任务",
            crate::executor::Trigger::Paused => {
                "会员到期后超出额度的任务已暂停，请续费或在云端中心选择保留项"
            }
        };
        return Ok(notice(msg).into_response());
    }
    let queued = device::enqueue(&state.pool, auth.tenant, form.device, &form.task).await?;
    tracing::info!("网页触发任务「{name}」: queued={queued}");
    Ok(Redirect::to("/devices").into_response())
}

pub(super) async fn render_devices(
    state: &AppState,
    auth: &Auth,
    csrf: String,
    new_code: String,
    error: String,
) -> Result<Response, AppError> {
    let devices = device::list_devices(&state.pool, auth.tenant).await?;
    let commands = device::recent_commands(&state.pool, auth.tenant, 20).await?;
    let tasks = TenantRepo::new(&state.pool, auth.tenant).tasks().await?;
    let task_name = task_names(&tasks);
    let now = chrono::Utc::now().timestamp();
    let view = DevicesView {
        csrf,
        email: auth.email.clone(),
        is_admin: auth.is_admin,
        devices: devices
            .iter()
            .map(|d| DeviceRow {
                id: d.id,
                name: d.name.clone(),
                last_seen: d.last_seen_at.map(fmt_bj).unwrap_or_else(|| "从未".into()),
                created: fmt_bj(d.created_at),
                online: d.last_seen_at.is_some_and(|t| now - t < 120),
            })
            .collect(),
        commands: commands
            .iter()
            .map(|c| CommandRowView {
                task: task_name(Some(c.device_id), &c.task_local_id),
                status: crate::labels::command_status_label(&c.status),
                created: fmt_bj(c.created_at),
                detail: workspace::detail(&c.detail).into(),
            })
            .collect(),
        new_code,
        error,
    };
    Ok(Html(view.render()?).into_response())
}

// ---------- 设备 API ----------

pub(super) async fn api_pair(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<PairReq>,
) -> Response {
    if !state.pair_failures.allowed("pair") {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({"error": "尝试次数过多，请稍后再试"})),
        )
            .into_response();
    }
    match device::pair(&state.pool, &req.code, &req.name).await {
        Ok(Some(paired)) => {
            state.pair_failures.clear("pair");
            tracing::info!("设备配对成功: {}（{}）", paired.auth.name, paired.email);
            // 推荐奖励有效条件：新用户首次成功绑定设备即达成（方案 §3.11）
            if let Err(e) = crate::membership_referral::on_device_bound(
                &state.pool,
                paired.auth.tenant,
                chrono::Utc::now().timestamp(),
            )
            .await
            {
                tracing::warn!("推荐关系达成（绑定设备）处理失败: {e:#}");
            }
            axum::Json(json!({
                "token": paired.token,
                "device_id": paired.auth.device_id,
                "email": paired.email,
            }))
            .into_response()
        }
        Ok(None) => {
            state.pair_failures.note_failure("pair");
            (
                StatusCode::UNAUTHORIZED,
                axum::Json(json!({"error": "配对码无效或已过期"})),
            )
                .into_response()
        }
        Err(e) => {
            if let Some(q) = e.downcast_ref::<crate::quota::QuotaExceeded>() {
                return (StatusCode::FORBIDDEN, axum::Json(q.to_json())).into_response();
            }
            tracing::warn!("配对失败: {e:#}");
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({"error": e.to_string()})),
            )
                .into_response()
        }
    }
}

pub(super) async fn api_snapshot(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    headers: axum::http::HeaderMap,
    axum::Json(req): axum::Json<SnapshotReq>,
) -> Response {
    if req.schema > crate::version::SNAPSHOT_SCHEMA {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "桌面端版本太新，服务端还不认识这份快照"})),
        )
            .into_response();
    }
    // 新客户端预检只读名额。旧客户端仍可按原协议直接交接，最终提交会再次校验。
    if headers.contains_key("x-timerbox-quota-preview") {
        let Ok(mut db) = state.pool.acquire().await else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let count = req.tasks.iter().filter(|t| t.executor == "cloud").count() as i64;
        return match crate::quota::check_tasks(&mut db, dev.tenant, dev.device_id, count + 1).await
        {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(q) => (StatusCode::FORBIDDEN, axum::Json(q.to_json())).into_response(),
        };
    }
    match device::snapshot_with_handoffs(&state.pool, &dev, &req.tasks, req.handoffs).await {
        Ok(handoffs) => {
            state.scheduler_wake.notify_one();
            axum::Json(json!({"accepted": req.tasks.len(), "handoffs": handoffs})).into_response()
        }
        Err(e) => {
            // 套餐配额超限（方案 §8）：返回结构化错误，新客户端据此引导升级/管理名额；
            // 旧客户端只读 `error` 字段，仍能看懂。
            if let Some(q) = e.downcast_ref::<crate::quota::QuotaExceeded>() {
                tracing::info!(
                    "快照因套餐配额被拒: {} {} {}/{}",
                    q.code,
                    q.error,
                    q.used,
                    q.limit
                );
                return (StatusCode::FORBIDDEN, axum::Json(q.to_json())).into_response();
            }
            tracing::warn!("快照被拒绝: {e:#}");
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({"error": e.to_string()})),
            )
                .into_response()
        }
    }
}

pub(super) async fn api_heartbeat(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
) -> Response {
    match device::take_commands(&state.pool, &dev).await {
        Ok(commands) => axum::Json(json!({
            "server_time": chrono::Utc::now().timestamp(),
            "commands": commands
                .into_iter()
                .map(|c| json!({"id": c.id, "task": c.task_local_id}))
                .collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => {
            tracing::error!("取命令失败: {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response()
        }
    }
}

/// 桌面端的云端任务「立即执行」。设备令牌只能触发自己名下的云端任务。
pub(super) async fn api_device_trigger(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Path(task_id): Path<String>,
) -> Response {
    let Some((executor, _)) =
        (match device::task_device(&state.pool, dev.tenant, dev.device_id, &task_id).await {
            Ok(row) => row,
            Err(_) => return device_unauthorized("读取任务失败"),
        })
    else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": "没有这项任务"})),
        )
            .into_response();
    };
    if executor != "cloud" {
        return (
            StatusCode::CONFLICT,
            axum::Json(json!({"error": "这项任务当前不由云端执行"})),
        )
            .into_response();
    }
    match crate::executor::trigger(&state.pool, dev.tenant, dev.device_id, &task_id).await {
        Ok(status) => axum::Json(json!({"status": match status {
            crate::executor::Trigger::Queued => { state.scheduler_wake.notify_one(); "queued" },
            crate::executor::Trigger::AlreadyQueued => "already_queued",
            crate::executor::Trigger::AlreadyDone => "already_done",
            crate::executor::Trigger::QuotaFull => "quota_full",
            crate::executor::Trigger::NotCloud => "not_cloud",
            crate::executor::Trigger::Paused => "paused",
        }}))
        .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"error": "提交云端作业失败"})),
        )
            .into_response(),
    }
}

pub(super) async fn api_ack(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Path(id): Path<String>,
    axum::Json(req): axum::Json<AckReq>,
) -> Response {
    match device::ack_command(&state.pool, &dev, &id, &req.status, &req.detail).await {
        Ok(ok) => axum::Json(json!({"ok": ok})).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

pub(super) async fn api_device_runs(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Query(q): Query<SinceQuery>,
) -> Response {
    match device::runs_since(
        &state.pool,
        dev.tenant,
        dev.device_id,
        q.since.unwrap_or(0),
        q.limit.unwrap_or(50),
    )
    .await
    {
        Ok(runs) => axum::Json(runs).into_response(),
        Err(e) => {
            tracing::error!("读运行记录失败: {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response()
        }
    }
}
