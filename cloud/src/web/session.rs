use super::*;

pub(super) async fn login_form(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
) -> Result<Html<String>, AppError> {
    let view = LoginView {
        registration_open: registration_open(&state).await,
        csrf,
        email: String::new(),
        error: String::new(),
    };
    Ok(Html(view.render()?))
}

pub(super) async fn login(
    State(state): State<AppState>,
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
        };
        return Ok((StatusCode::BAD_REQUEST, Html(view.render()?)).into_response());
    }
    let email = auth::normalize_email(&form.email);
    if !state.login_failures.allowed(&email) {
        let view = LoginView {
            registration_open,
            csrf,
            email,
            error: "尝试次数过多，请 15 分钟后再试".into(),
        };
        return Ok((StatusCode::TOO_MANY_REQUESTS, Html(view.render()?)).into_response());
    }
    match auth::login_tenant(&state.pool, &email, &form.password).await? {
        Some(tenant) => {
            state.login_failures.clear(&email);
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
            tracing::warn!("登录失败: {email}");
            let view = LoginView {
                registration_open,
                csrf,
                email,
                error: "邮箱或密码不对".into(),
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
    match auth::join_with_invite(&state.pool, &form.code, &form.email, &form.password).await {
        Ok(tenant) => {
            let csrf_token = auth::random_token(16);
            let token = auth::create_session(&state.pool, tenant, &csrf_token).await?;
            tracing::info!("邀请注册成功: {}", auth::normalize_email(&form.email));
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
