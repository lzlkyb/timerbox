//! 桌面 App 使用的 JSON API。个人会话负责用户操作，设备令牌仍只负责后台同步。

use super::*;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::{StatusCode, header, request::Parts};
use axum::routing::{delete, get, post};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/api/app/login", post(login))
        .route("/api/app/register/code", post(register_code))
        .route("/api/app/register", post(register))
        .route("/api/app/password/code", post(password_code))
        .route("/api/app/password/reset", post(password_reset))
        .route("/api/app/logout", post(logout))
        .route("/api/app/me", get(me))
        .route("/api/app/dashboard", get(dashboard))
        .route("/api/app/devices", get(devices).post(register_device))
        .route("/api/app/devices/{id}", delete(revoke_device))
        .route("/api/app/tasks", get(tasks))
        .route("/api/app/runs", get(runs))
        .route("/api/app/jobs", get(jobs))
        .route(
            "/api/app/devices/{device}/tasks/{task}/trigger",
            post(trigger),
        )
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": message}))).into_response()
}

/// Native App 会话只用于用户交互；后台心跳继续使用独立设备令牌。
pub(crate) struct AppAuth(pub(crate) Auth);

impl FromRequestParts<AppState> for AppAuth {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let Some(token) = token else {
            return Err(json_error(StatusCode::UNAUTHORIZED, "请先登录云端账号"));
        };
        let row = auth::session(&state.pool, token)
            .await
            .map_err(|_| json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取云端会话失败"))?;
        let Some(session) = row else {
            return Err(json_error(
                StatusCode::UNAUTHORIZED,
                "云端登录已过期，请重新登录",
            ));
        };
        Ok(Self(Auth {
            tenant: TenantId(session.tenant_id),
            email: session.email,
            is_admin: session.is_admin,
        }))
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    axum::Json(req): axum::Json<LoginRequest>,
) -> Response {
    let email = auth::normalize_email(&req.email);
    let ip_key = ip.map(|ip| format!("ip:{ip}"));
    let over_email = !state.login_failures.allowed(&email);
    let over_ip = ip_key
        .as_deref()
        .is_some_and(|key| !state.login_failures.allowed_with(key, auth::IP_FAIL_LIMIT));
    if over_email || over_ip {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "尝试次数过多，请 15 分钟后再试",
        );
    }

    match auth::login_tenant(&state.pool, &email, &req.password).await {
        Ok(Some(tenant)) => {
            state.login_failures.clear(&email);
            if let Some(key) = ip_key.as_deref() {
                state.login_failures.clear(key);
            }
            match start_session(&state, tenant).await {
                Ok(response) => response,
                Err(message) => json_error(StatusCode::INTERNAL_SERVER_ERROR, message),
            }
        }
        Ok(None) => {
            state.login_failures.note_failure(&email);
            if let Some(key) = ip_key.as_deref() {
                state.login_failures.note_failure(key);
            }
            json_error(StatusCode::UNAUTHORIZED, "邮箱或密码不对")
        }
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "登录服务暂不可用"),
    }
}

/// 建个人会话并返回与登录同形的响应体。登录与自助注册共用。
async fn start_session(state: &AppState, tenant: TenantId) -> Result<Response, &'static str> {
    start_session_with(state, tenant, json!({})).await
}

/// 同 [`start_session`]，并允许调用方在响应体里追加字段（例如注册赠礼信息）。
/// 旧客户端只读已知字段，多余字段会被忽略。
async fn start_session_with(
    state: &AppState,
    tenant: TenantId,
    extra: Value,
) -> Result<Response, &'static str> {
    let token = auth::create_session(&state.pool, tenant, &auth::random_token(16))
        .await
        .map_err(|_| "创建登录会话失败")?;
    let row = auth::session(&state.pool, &token)
        .await
        .map_err(|_| "读取登录会话失败")?
        .ok_or("读取登录会话失败")?;
    let mut body = json!({
        "token": token,
        "email": row.email,
        "is_admin": row.is_admin,
        "expires_at": Utc::now().timestamp() + auth::SESSION_SECS,
    });
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            body[k] = v;
        }
    }
    Ok(axum::Json(body).into_response())
}

#[derive(Deserialize)]
struct RegisterCodeRequest {
    email: String,
}

async fn register_code(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    axum::Json(req): axum::Json<RegisterCodeRequest>,
) -> Response {
    match crate::registration::send_code(&state, ip, &req.email).await {
        Ok(()) => axum::Json(json!({
            "ok": true,
            "message": "验证码已发送，10 分钟内有效。没收到请检查垃圾邮件；如果这个邮箱已经注册过，不会收到验证码，请直接登录或找回密码。",
        }))
        .into_response(),
        Err(e) => json_error(e.status(), &e.message()),
    }
}

async fn password_code(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    axum::Json(req): axum::Json<RegisterCodeRequest>,
) -> Response {
    match crate::registration::send_reset_code(&state, ip, &req.email).await {
        Ok(()) => axum::Json(json!({
            "ok": true,
            "message": "如果这个邮箱已注册，验证码已经发出，10 分钟内有效。没收到请检查垃圾邮件。",
        }))
        .into_response(),
        Err(e) => json_error(e.status(), &e.message()),
    }
}

#[derive(Deserialize)]
struct PasswordResetRequest {
    email: String,
    code: String,
    password: String,
}

/// 邮箱验证码重置密码；成功后直接建新会话，和登录返回同形。
async fn password_reset(
    State(state): State<AppState>,
    axum::Json(req): axum::Json<PasswordResetRequest>,
) -> Response {
    let tenant =
        match crate::registration::reset_password(&state, &req.email, &req.code, &req.password)
            .await
        {
            Ok(tenant) => tenant,
            Err(e) => return json_error(e.status(), &e.message()),
        };
    match start_session(&state, tenant).await {
        Ok(response) => response,
        Err(message) => json_error(StatusCode::INTERNAL_SERVER_ERROR, message),
    }
}

#[derive(Deserialize)]
struct RegisterRequest {
    email: String,
    code: String,
    password: String,
    /// 旧客户端会传确认密码；新客户端不传，传了仍要求一致。
    #[serde(default)]
    password_confirm: String,
    #[serde(default)]
    terms: bool,
    /// 老用户推荐码（方案 §3.11 / §8 可选字段）：旧客户端不传按普通注册处理，
    /// 无效或不符合条件时也不阻止注册，只是不建立推荐关系。
    #[serde(default)]
    referral_code: String,
}

async fn register(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    axum::Json(req): axum::Json<RegisterRequest>,
) -> Response {
    let signup_ip = ip.map(|a| a.to_string());
    let tenant = match crate::registration::register_account_with(
        &state,
        &req.email,
        &req.code,
        &req.password,
        &req.password_confirm,
        req.terms,
        Some(req.referral_code.as_str()),
        signup_ip.as_deref(),
    )
    .await
    {
        Ok(tenant) => tenant,
        Err(e) => return json_error(e.status(), &e.message()),
    };
    // 注册赠礼（方案 §3.8）：开关打开时新账号自动获赠 1 个月 Starter；把结果随注册响应带回，
    // 桌面端据此明确展示「已赠送 1 个月 Starter 会员」。旧服务端没有该字段，按未赠送处理。
    let gift =
        crate::membership_gifts::register_gift_value(&state.pool, tenant, Utc::now().timestamp())
            .await;
    match start_session_with(&state, tenant, json!({"register_gift": gift})).await {
        Ok(response) => response,
        Err(message) => json_error(StatusCode::INTERNAL_SERVER_ERROR, message),
    }
}

async fn logout(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    headers: HeaderMap,
) -> Response {
    let Some(token) = bearer(&headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "请先登录云端账号");
    };
    match crate::auth::delete_session(&state.pool, token).await {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(_) => {
            let _ = auth;
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "退出登录失败")
        }
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

async fn me(AppAuth(auth): AppAuth) -> Response {
    axum::Json(json!({
        "email": auth.email,
        "is_admin": auth.is_admin,
        "tenant_id": auth.tenant.0,
    }))
    .into_response()
}

fn app_task(task: crate::models::Task) -> Value {
    json!({
        "local_id": task.local_id,
        "kind": task.kind,
        "name": task.name,
        "executor": task.executor,
        "enabled": task.enabled,
        "schedule": serde_json::from_str::<Value>(&task.schedule_json).unwrap_or(Value::Null),
        "device_id": task.device_id,
        "device_name": task.device_name,
        "cloud_capable": task.cloud_capable,
        "updated_at": task.updated_at,
        "next_run_at": task.next_run_at,
        "timezone": task.timezone,
        "paused": task.paused,
    })
}

async fn dashboard(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let repo = TenantRepo::new(&state.pool, auth.tenant);
    let tasks = match repo.tasks().await {
        Ok(rows) => rows.into_iter().map(app_task).collect::<Vec<_>>(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取任务失败"),
    };
    let devices = match device::list_devices(&state.pool, auth.tenant).await {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取设备失败"),
    };
    let mut runs = match repo.runs(100).await {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取执行记录失败"),
    };
    for run in &mut runs {
        if let Some(summary) = crate::executor::balance_text(run.balance_json.as_deref()) {
            run.detail.push_str(" · ");
            run.detail.push_str(&summary);
        }
    }
    let jobs = match crate::executor::recent_jobs(&state.pool, auth.tenant, 100).await {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取云端作业失败"),
    };
    // 编码值保持原样（旧客户端仍按它判断），额外附中文 label 供桌面端直接展示。
    let runs: Vec<Value> = runs.into_iter().map(run_with_labels).collect();
    let jobs: Vec<Value> = jobs.into_iter().map(job_with_labels).collect();
    // 每日执行按租户统一计量时区核算（方案 §4.2），reset_at 是下一次额度重置时间
    let now = Utc::now().timestamp();
    let quota = match crate::quota::for_tenant(&state.pool, auth.tenant).await {
        Ok(limits) => match crate::usage::window(&state.pool, now).await {
            Ok(win) => crate::quota::cloud_runs_used(&state.pool, auth.tenant, now)
                .await
                .ok()
                .map(|used| {
                    json!({
                        "used": used,
                        "limit": limits.cloud_runs,
                        "timezone": win.timezone,
                        "reset_at": win.end,
                    })
                }),
            Err(_) => None,
        },
        Err(_) => None,
    };
    // 会员信息（方案 §8 的可选字段）：旧客户端不认识这些键会忽略，读失败时整项为 null，
    // 不让会员接口故障影响任务/设备列表的展示。
    let membership = crate::web_billing::status_value(&state, auth.tenant)
        .await
        .ok();
    let unread_notices = crate::notices::counts(&state.pool, auth.tenant.0)
        .await
        .map(|c| c.unread)
        .unwrap_or(0);
    axum::Json(json!({
        "email": auth.email,
        "cloud_run_quota": quota,
        "is_admin": auth.is_admin,
        "admin_api": true,
        "membership": membership,
        "unread_notices": unread_notices,
        "tasks": tasks,
        "devices": devices,
        "runs": runs,
        "jobs": jobs,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct DeviceRequest {
    #[serde(default)]
    name: String,
}

async fn register_device(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<DeviceRequest>,
) -> Response {
    match device::register(&state.pool, auth.tenant, &req.name).await {
        Ok(device) => {
            // 推荐奖励有效条件：新用户首次成功绑定设备即达成（方案 §3.11）
            if let Err(e) = crate::membership_referral::on_device_bound(
                &state.pool,
                auth.tenant,
                Utc::now().timestamp(),
            )
            .await
            {
                tracing::warn!("推荐关系达成（绑定设备）处理失败: {e:#}");
            }
            axum::Json(json!({
                "token": device.token,
                "device_id": device.auth.device_id,
                "email": auth.email,
                "name": device.auth.name,
            }))
            .into_response()
        }
        Err(e) => {
            if let Some(q) = e.downcast_ref::<crate::quota::QuotaExceeded>() {
                return (StatusCode::FORBIDDEN, axum::Json(q.to_json())).into_response();
            }
            json_error(StatusCode::BAD_REQUEST, "创建设备连接失败")
        }
    }
}

async fn devices(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    match device::list_devices(&state.pool, auth.tenant).await {
        Ok(rows) => axum::Json(json!(rows)).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取设备失败"),
    }
}

async fn revoke_device(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
) -> Response {
    match device::revoke(&state.pool, auth.tenant, id, &auth.email).await {
        Ok(true) => axum::Json(json!({"ok": true})).into_response(),
        Ok(false) => json_error(StatusCode::NOT_FOUND, "没有这台设备"),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "解除设备连接失败"),
    }
}

async fn tasks(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let repo = TenantRepo::new(&state.pool, auth.tenant);
    match repo.tasks().await {
        Ok(rows) => axum::Json(rows.into_iter().map(app_task).collect::<Vec<_>>()).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取任务失败"),
    }
}

fn run_with_labels(run: crate::models::Run) -> Value {
    let outcome_label = crate::labels::outcome_label(&run.outcome);
    let trigger_label = crate::labels::trigger_label(&run.trigger);
    let mut value = serde_json::to_value(&run).unwrap_or(Value::Null);
    value["outcome_label"] = json!(outcome_label);
    value["trigger_label"] = json!(trigger_label);
    value
}

fn job_with_labels(job: crate::executor::Job) -> Value {
    let status_label = crate::labels::job_status_label(&job.status);
    let trigger_label = crate::labels::trigger_label(&job.trigger);
    let kind_label = crate::labels::kind_label(&job.kind);
    let mut value = serde_json::to_value(&job).unwrap_or(Value::Null);
    value["status_label"] = json!(status_label);
    value["trigger_label"] = json!(trigger_label);
    value["kind_label"] = json!(kind_label);
    value
}

async fn runs(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<LimitQuery>,
) -> Response {
    let repo = TenantRepo::new(&state.pool, auth.tenant);
    match repo.runs(q.limit.unwrap_or(50)).await {
        Ok(rows) => {
            axum::Json(rows.into_iter().map(run_with_labels).collect::<Vec<_>>()).into_response()
        }
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取执行记录失败"),
    }
}

async fn jobs(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    match crate::executor::recent_jobs(&state.pool, auth.tenant, 100).await {
        Ok(rows) => {
            axum::Json(rows.into_iter().map(job_with_labels).collect::<Vec<_>>()).into_response()
        }
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取云端作业失败"),
    }
}

async fn trigger(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path((device_id, task_id)): Path<(i64, String)>,
) -> Response {
    let Some((executor, _)) =
        (match device::task_device(&state.pool, auth.tenant, device_id, &task_id).await {
            Ok(row) => row,
            Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取任务失败"),
        })
    else {
        return json_error(StatusCode::NOT_FOUND, "没有这项任务");
    };
    if executor == "cloud" {
        match crate::executor::trigger(&state.pool, auth.tenant, device_id, &task_id).await {
            Ok(status) => {
                if matches!(status, crate::executor::Trigger::Queued) {
                    state.scheduler_wake.notify_one();
                }
                axum::Json(json!({"kind": "cloud", "status": trigger_status(status)}))
                    .into_response()
            }
            Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "提交云端作业失败"),
        }
    } else {
        match device::enqueue(&state.pool, auth.tenant, device_id, &task_id).await {
            Ok(queued) => axum::Json(json!({
                "kind": "device",
                "status": if queued { "queued" } else { "already_queued" },
            }))
            .into_response(),
            Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "向设备发送任务失败"),
        }
    }
}

fn trigger_status(status: crate::executor::Trigger) -> &'static str {
    match status {
        crate::executor::Trigger::Queued => "queued",
        crate::executor::Trigger::AlreadyQueued => "already_queued",
        crate::executor::Trigger::AlreadyDone => "already_done",
        crate::executor::Trigger::QuotaFull => "quota_full",
        crate::executor::Trigger::NotCloud => "not_cloud",
        crate::executor::Trigger::Paused => "paused",
    }
}
