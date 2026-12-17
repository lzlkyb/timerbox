use super::*;

pub(super) async fn dashboard(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
) -> Result<Html<String>, AppError> {
    let repo = TenantRepo::new(&state.pool, auth.tenant);
    let tasks = repo.tasks().await?;
    let runs = repo.runs(20).await?;
    let counts = repo.counts().await?;
    let devices = repo.devices().await?;
    // 运行记录和作业只存 task_local_id，展示时优先换成任务中文名（回退本地 ID）。
    let task_names: std::collections::HashMap<&str, &str> = tasks
        .iter()
        .map(|t| (t.local_id.as_str(), t.name.as_str()))
        .collect();
    let task_name = |local_id: &str| {
        task_names
            .get(local_id)
            .map(|name| (*name).to_string())
            .unwrap_or_else(|| local_id.to_string())
    };

    let view = DashboardView {
        csrf,
        email: auth.email,
        is_admin: auth.is_admin,
        tasks: tasks
            .iter()
            .map(|t| TaskRow {
                local_id: t.local_id.clone(),
                kind_label: crate::labels::kind_label(&t.kind),
                name: t.name.clone(),
                executor: t.executor.clone(),
                enabled: t.enabled,
                updated: fmt_bj(t.updated_at),
                device_id: t.device_id.unwrap_or(0),
                device: t.device_name.clone().unwrap_or_else(|| "未配对".into()),
                cloud: t.executor == "cloud",
            })
            .collect(),
        runs: runs
            .iter()
            .map(|r| RunRow {
                time: fmt_bj(r.created_at),
                task: match r.account.as_ref().filter(|s| !s.is_empty()) {
                    Some(account) => format!("{} · {account}", task_name(&r.task_local_id)),
                    None => task_name(&r.task_local_id),
                },
                site: r.site.clone().unwrap_or_default(),
                outcome: crate::labels::outcome_label(&r.outcome),
                detail: match crate::executor::balance_text(r.balance_json.as_deref()) {
                    Some(b) => format!("{} · {b}", r.detail),
                    None => r.detail.clone(),
                },
            })
            .collect(),
        task_count: counts.tasks,
        runs_today: counts.runs_today,
        runs_total: counts.runs_total,
        device_count: devices.len() as i64,
        jobs: crate::executor::recent_jobs(&state.pool, auth.tenant, 12)
            .await?
            .into_iter()
            .map(|j| JobRow {
                task: task_name(&j.task_local_id),
                day: j.business_day.clone(),
                status: crate::labels::job_status_label(&j.status),
                detail: j.detail.clone(),
                at: fmt_bj(j.updated_at),
            })
            .collect(),
        creds: crate::credentials::list(&state.pool, auth.tenant)
            .await?
            .into_iter()
            .map(|c| CredRow {
                kind_id: c.kind.clone(),
                kind: if c.kind == crate::credentials::KIND_ZEPP {
                    "Zepp 账号".to_string()
                } else {
                    "站点令牌".to_string()
                },
                subject: c.subject.clone(),
                label: c.label.clone(),
                origin: c.origin.clone(),
                fingerprint: c.fingerprint.clone(),
                device_id: c.device_id.unwrap_or_default(),
                device: c.device.clone(),
            })
            .collect(),
    };
    Ok(Html(view.render()?))
}

// ---------- 管理端 ----------

pub(super) async fn admin_page(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
) -> Result<Response, AppError> {
    if !auth.is_admin {
        return Ok((StatusCode::FORBIDDEN, notice("需要管理员权限")).into_response());
    }
    render_admin(
        &state,
        &auth,
        csrf,
        String::new(),
        String::new(),
        String::new(),
    )
    .await
}

pub(super) async fn admin_script() -> impl IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/javascript; charset=utf-8",
        )],
        include_str!("../../assets/admin.js"),
    )
}

pub(super) async fn admin_new_invite(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if !auth.is_admin {
        return Ok((StatusCode::FORBIDDEN, notice("需要管理员权限")).into_response());
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, notice("页面已过期，请刷新后重试")).into_response());
    }
    let invite = crate::admin::create_invite(&state, auth.tenant).await?;
    tracing::info!("管理员 {} 生成了邀请码", auth.email);
    render_admin(
        &state,
        &auth,
        csrf,
        invite.code,
        String::new(),
        String::new(),
    )
    .await
}

#[derive(Deserialize)]
pub(super) struct PasswordForm {
    #[serde(rename = "_csrf")]
    pub(super) csrf: String,
    pub(super) mode: String,
    /// set 模式下必填；reset 模式下忽略，由服务端随机生成。
    pub(super) password: String,
}

/// 管理员给普通用户改密或重置。临时密码直接渲染在本次响应里：不进 URL、
/// 不写审计、刷新即消失。
pub(super) async fn admin_password(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(id): Path<i64>,
    Form(form): Form<PasswordForm>,
) -> Result<Response, AppError> {
    if !auth.is_admin {
        return Ok((StatusCode::FORBIDDEN, notice("需要管理员权限")).into_response());
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, notice("页面已过期，请刷新后重试")).into_response());
    }
    match crate::admin::set_user_password(&state, &auth.email, id, &form.mode, &form.password).await
    {
        Ok(plain) => {
            render_admin(
                &state,
                &auth,
                csrf,
                String::new(),
                plain.unwrap_or_default(),
                String::new(),
            )
            .await
        }
        Err(crate::admin::OpError::Invalid(msg)) => {
            render_admin(&state, &auth, csrf, String::new(), String::new(), msg).await
        }
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}

pub(super) async fn render_admin(
    state: &AppState,
    auth: &Auth,
    csrf: String,
    new_code: String,
    new_password: String,
    error: String,
) -> Result<Response, AppError> {
    let overview = crate::admin::overview(state).await?;
    let tenants = overview.tenants.clone();
    let new_code_url = if new_code.is_empty() {
        String::new()
    } else {
        state.config.join_url(&new_code)
    };
    let seconds = state.started_at.elapsed().as_secs();
    let view = AdminView {
        uptime: format!(
            "{} 天 {:02}:{:02}:{:02}",
            seconds / 86400,
            seconds / 3600 % 24,
            seconds / 60 % 60,
            seconds % 60
        ),
        migration: sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&state.pool)
            .await?,
        version: env!("CARGO_PKG_VERSION"),
        built_at: crate::bjtime::fmt_rfc3339(crate::version::BUILT_AT),
        changelog: include_str!("../../CHANGELOG.md"),
        csrf,
        email: auth.email.clone(),
        tenants: tenants
            .iter()
            .map(|t| TenantRow {
                id: t.id,
                email: t.email.clone(),
                role: if t.is_admin { "管理员" } else { "用户" }.into(),
                status: crate::labels::tenant_status_label(&t.status),
                source: crate::labels::register_source_label(&t.source),
                active: t.status == "active",
                created: fmt_bj(t.created_at),
            })
            .collect(),
        stats: overview.stats.clone(),
        trends: {
            let max_runs = overview
                .trends
                .iter()
                .map(|d| d.runs)
                .max()
                .unwrap_or(0)
                .max(1);
            let max_tenants = overview
                .trends
                .iter()
                .map(|d| d.tenants)
                .max()
                .unwrap_or(0)
                .max(1);
            overview
                .trends
                .iter()
                .map(|d| AdminTrendRow {
                    day: d.day[5..].to_string(),
                    tenants: d.tenants,
                    runs: d.runs,
                    successful: d.successful_runs,
                    failed: d.failed_runs,
                    run_width: d.runs * 100 / max_runs,
                    tenant_width: d.tenants * 100 / max_tenants,
                })
                .collect()
        },
        sites: overview
            .sites
            .into_iter()
            .take(5)
            .map(|s| AdminSiteRow {
                site: s.site,
                used: s.used_today,
                cap: s.daily_cap,
                usage_width: if s.daily_cap > 0 {
                    (s.used_today * 100 / s.daily_cap).min(100)
                } else {
                    0
                },
                status: crate::labels::site_status_label(&s.status),
            })
            .collect(),
        workers: overview
            .workers
            .into_iter()
            .map(|w| AdminWorkerRow {
                name: crate::labels::worker_label(w.name),
                up: w.up,
                restarts: w.restarts,
                errors: w.errors,
                last_poll_seconds: w.last_poll_seconds,
            })
            .collect(),
        new_code,
        new_code_url,
        new_password,
        error,
    };
    Ok(Html(view.render()?).into_response())
}

// ---------- 只读 API（M2 起给桌面端/执行器用） ----------
