use super::*;

pub(super) async fn login_form(
    State(state): State<AppState>,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
) -> Result<Html<String>, AppError> {
    let view = LoginView {
        registration_open: registration_open(&state).await,
        csrf,
        email: String::new(),
        error: String::new(),
        insecure,
    };
    Ok(Html(view.render()?))
}

pub(super) async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    Form(form): Form<LoginForm>,
) -> Result<Response, AppError> {
    let registration_open = registration_open(&state).await;
    if form.csrf != csrf {
        let view = LoginView {
            registration_open,
            csrf,
            email: form.email,
            error: "页面已过期，请刷新后重试".into(),
            insecure,
        };
        return Ok((StatusCode::BAD_REQUEST, Html(view.render()?)).into_response());
    }
    let email = auth::normalize_email(&form.email);

    // 两把尺子一起量：
    //   email 维度 —— 挡住针对某个账号的定向爆破
    //   ip    维度 —— 挡住「换邮箱不停试」的撞库，单靠 email 计数拦不住
    // 拿不到 IP 时只按 email 计，不做 IP 判断（见 ClientIp 的注释，绝不共用同一个桶）。
    let ip_key = ip.map(|ip| format!("ip:{ip}"));
    let over_email = !state.login_failures.allowed(&email);
    let over_ip = ip_key
        .as_deref()
        .is_some_and(|k| !state.login_failures.allowed_with(k, auth::IP_FAIL_LIMIT));
    if over_email || over_ip {
        let view = LoginView {
            registration_open,
            csrf,
            email,
            error: "尝试次数过多，请 15 分钟后再试".into(),
            insecure,
        };
        return Ok((StatusCode::TOO_MANY_REQUESTS, Html(view.render()?)).into_response());
    }
    match auth::login_tenant(&state.pool, &email, &form.password).await? {
        Some(tenant) => {
            state.login_failures.clear(&email);
            // 登录成功也清 IP 计数：同一出口下的正常用户不该被别人的失败连累。
            if let Some(k) = ip_key.as_deref() {
                state.login_failures.clear(k);
            }
            let csrf_token = auth::random_token(16);
            let token = auth::create_session(&state.pool, tenant, &csrf_token).await?;
            let cookie = auth::cookie_header(
                SESSION_COOKIE,
                &token,
                auth::SESSION_SECS,
                state.config.secure_cookies,
            );
            tracing::info!("登录成功: {email}");
            Ok(redirect_with_cookie("/", cookie))
        }
        None => {
            state.login_failures.note_failure(&email);
            if let Some(k) = ip_key.as_deref() {
                state.login_failures.note_failure(k);
            }
            tracing::warn!(
                "登录失败: {email} (来源 {})",
                ip.map_or_else(|| "-".into(), |v| v.to_string())
            );
            let view = LoginView {
                registration_open,
                csrf,
                email,
                error: "邮箱或密码不对".into(),
                insecure,
            };
            Ok((StatusCode::UNAUTHORIZED, Html(view.render()?)).into_response())
        }
    }
}

pub(super) async fn logout(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    headers: HeaderMap,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    if let Some(token) = auth::cookie_value(&headers, SESSION_COOKIE) {
        auth::delete_session(&state.pool, &token).await?;
    }
    Ok(redirect_with_cookie(
        "/login",
        auth::clear_cookie_header(SESSION_COOKIE, state.config.secure_cookies),
    ))
}

// ---------- 忘记管理员密码 ----------

pub(super) async fn forgot_form(Csrf(csrf): Csrf) -> Result<Html<String>, AppError> {
    let view = ForgotView {
        csrf,
        email: String::new(),
        error: String::new(),
    };
    Ok(Html(view.render()?))
}

#[derive(Deserialize)]
pub(super) struct ForgotForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    email: String,
    code: String,
    password: String,
}

/// 用管理员恢复码重置密码。邮箱或码错了回同一句话，不透露账号是否存在。
pub(super) async fn forgot_submit(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    Form(form): Form<ForgotForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match crate::admin::reset_admin_password(&state, &form.email, &form.code, &form.password).await
    {
        Ok(()) => Ok(notice(
            "密码已重置，请用新密码登录；原来的登录会话已全部失效。",
        )),
        Err(crate::admin::OpError::Invalid(msg)) => {
            let view = ForgotView {
                csrf,
                email: form.email,
                error: msg,
            };
            Ok(Html(view.render()?).into_response())
        }
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}

// ---------- 邀请注册 ----------

pub(super) async fn join_form(
    Csrf(csrf): Csrf,
    Query(q): Query<JoinQuery>,
) -> Result<Html<String>, AppError> {
    let view = JoinView {
        csrf,
        code: auth::normalize_code(q.code.as_deref().unwrap_or("")),
        email: String::new(),
        error: String::new(),
    };
    Ok(Html(view.render()?))
}

pub(super) async fn join(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    Form(form): Form<JoinForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        let view = JoinView {
            csrf,
            code: form.code,
            email: form.email,
            error: "页面已过期，请刷新后重试".into(),
        };
        return Ok((StatusCode::BAD_REQUEST, Html(view.render()?)).into_response());
    }
    if form.password_confirm.is_empty() || form.password != form.password_confirm {
        let error = if form.password_confirm.is_empty() {
            "请再输入一次密码"
        } else {
            "两次输入的密码不一致"
        };
        let view = JoinView {
            csrf,
            code: form.code,
            email: form.email,
            error: error.into(),
        };
        return Ok((StatusCode::BAD_REQUEST, Html(view.render()?)).into_response());
    }
    match auth::join_with_invite(&state.pool, &form.code, &form.email, &form.password).await {
        Ok(tenant) => {
            let csrf_token = auth::random_token(16);
            let token = auth::create_session(&state.pool, tenant, &csrf_token).await?;
            let email = auth::normalize_email(&form.email);
            // 邀请注册补一条审计：邀请码只留前 4 位，带出邀请人邮箱方便追溯。
            let code = auth::normalize_code(&form.code);
            let prefix: String = code.chars().take(4).collect();
            let inviter: Option<(String,)> = sqlx::query_as(
                "SELECT t.email FROM invites i JOIN tenants t ON t.id = i.created_by \
                 WHERE i.used_by = ? LIMIT 1",
            )
            .bind(tenant.0)
            .fetch_optional(&state.pool)
            .await
            .unwrap_or(None);
            let detail = match inviter {
                Some((who,)) => format!("邀请码 {prefix}…，邀请人 {who}"),
                None => format!("邀请码 {prefix}…"),
            };
            if let Err(e) =
                crate::audit::record(&state.pool, Some(tenant), &email, "tenant.join", &detail)
                    .await
            {
                tracing::warn!("邀请注册审计记录失败: {e:#}");
            }
            tracing::info!("邀请注册成功: {email}");
            Ok(redirect_with_cookie(
                "/",
                auth::cookie_header(
                    SESSION_COOKIE,
                    &token,
                    auth::SESSION_SECS,
                    state.config.secure_cookies,
                ),
            ))
        }
        Err(e) => {
            tracing::warn!("邀请注册失败: {e}");
            let view = JoinView {
                csrf,
                code: form.code,
                email: form.email,
                error: e.to_string(),
            };
            Ok((StatusCode::BAD_REQUEST, Html(view.render()?)).into_response())
        }
    }
}

// ---------- 看板 ----------
