//! 开放注册（M7）：邮箱验证码 + 套餐配额 + 防滥用。
//!
//! 注册方式三档：invite（默认）、open、closed，管理员在运维页切换。
//! 开放注册必须先配好系统发信邮箱，否则验证码发不出去。
//!
//! 防滥用：
//! - 同一邮箱 15 分钟内最多发 5 次；
//! - 全站一小时最多发 30 封，防止拿注册接口刷别人的邮箱；
//! - 验证码只存哈希，10 分钟有效，错 5 次作废；
//! - 邮箱已注册时不发信，但对外提示一样，不泄露「这个邮箱有没有账号」。

use askama::Template;
use axum::Router;
use axum::extract::{Form, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rand::Rng;
use serde::Deserialize;

use crate::auth;
use crate::state::AppState;
use crate::web::{AppError, Csrf, IsInsecure, notice};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/register", get(register_form).post(register))
        .route("/register/send-code", post(send_code))
        .route("/terms", get(terms))
        .route("/privacy", get(privacy))
}

#[derive(Template)]
#[template(path = "register.html")]
struct RegisterView {
    csrf: String,
    email: String,
    code: String,
    error: String,
    message: String,
    /// 明文连接时为 true，页面上提醒「密码会明文传输」。
    insecure: bool,
}

fn view(
    csrf: String,
    email: String,
    code: String,
    error: String,
    message: String,
    insecure: bool,
) -> Response {
    match (RegisterView {
        csrf,
        email,
        code,
        error,
        message,
        insecure,
    })
    .render()
    {
        Ok(html) => (StatusCode::OK, axum::response::Html(html)).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response(),
    }
}

async fn open(state: &AppState) -> bool {
    crate::settings::registration_mode(&state.pool, &state.config.registration_default)
        .await
        .is_ok_and(|m| m == "open")
}

async fn register_form(
    State(state): State<AppState>,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    axum::extract::Query(q): axum::extract::Query<CodeQuery>,
) -> Response {
    if !open(&state).await {
        return notice("现在没有开放注册。需要账号请联系管理员索取邀请。").into_response();
    }
    view(
        csrf,
        String::new(),
        q.code.unwrap_or_default(),
        String::new(),
        String::new(),
        insecure,
    )
}

#[derive(Deserialize, Default)]
struct CodeQuery {
    #[serde(default)]
    code: Option<String>,
}

#[derive(Deserialize)]
struct SendCodeForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    email: String,
}

async fn send_code(
    State(state): State<AppState>,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    Form(form): Form<SendCodeForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    if !open(&state).await {
        return Ok(notice("现在没有开放注册").into_response());
    }
    let email = auth::normalize_email(&form.email);
    if !auth::valid_email(&email) {
        return Ok(view(
            csrf,
            form.email,
            String::new(),
            "邮箱格式不对".into(),
            String::new(),
            insecure,
        ));
    }
    if !state.login_failures.allowed(&format!("code:{email}")) {
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            axum::response::Html(
                RegisterView {
                    csrf,
                    email,
                    code: String::new(),
                    error: "验证码发得太频繁，请 15 分钟后再试".into(),
                    message: String::new(),
                    insecure,
                }
                .render()
                .unwrap_or_default(),
            ),
        )
            .into_response());
    }
    let now = chrono::Utc::now().timestamp();
    let (sent_hour,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM email_codes WHERE created_at > ?")
            .bind(now - 3600)
            .fetch_one(&state.pool)
            .await?;
    if sent_hour >= 30 {
        tracing::warn!("注册验证码一小时发送量达到上限");
        return Ok(view(
            csrf,
            email,
            String::new(),
            "验证码发送太频繁，请稍后再试".into(),
            String::new(),
            insecure,
        ));
    }
    let taken: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM tenants WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?;
    if taken.is_none() {
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000u32));
        sqlx::query(
            "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
             VALUES (?, ?, ?, ?, 0) \
             ON CONFLICT(email) DO UPDATE SET code_hash = excluded.code_hash, \
               expires_at = excluded.expires_at, created_at = excluded.created_at, attempts = 0",
        )
        .bind(&email)
        .bind(auth::token_hash(&code))
        .bind(now + 600)
        .bind(now)
        .execute(&state.pool)
        .await?;
        let body = format!(
            "你的注册验证码是 {code}，10 分钟内有效。\n\n如果不是你本人操作，忽略这封邮件即可。"
        );
        match crate::notify::send_system_mail(&state.config, &email, "TimerBox 注册验证码", &body)
            .await
        {
            Ok(()) => state.login_failures.note_failure(&format!("code:{email}")),
            Err(e) => {
                tracing::error!("注册验证码发送失败: {e:#}");
                return Ok(view(
                    csrf,
                    email,
                    String::new(),
                    "验证码没能发出去，请稍后再试或联系管理员".into(),
                    String::new(),
                    insecure,
                ));
            }
        }
    }
    Ok(view(
        csrf,
        email,
        String::new(),
        String::new(),
        "如果这个邮箱可以注册，验证码已经发出，10 分钟内有效。".into(),
        insecure,
    ))
}

#[derive(Deserialize)]
struct RegisterForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    email: String,
    password: String,
    /// 再次输入密码，防止注册时手滑输错。不回显到页面，也不落库。
    #[serde(default)]
    password_confirm: String,
    code: String,
    #[serde(default)]
    terms: Option<String>,
}

async fn register(
    State(state): State<AppState>,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    Form(form): Form<RegisterForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    if !open(&state).await {
        return Ok(notice("现在没有开放注册").into_response());
    }
    let email = auth::normalize_email(&form.email);
    let fail = |error: String| {
        view(
            csrf.clone(),
            email.clone(),
            String::new(),
            error,
            String::new(),
            insecure,
        )
    };
    if form.terms.as_deref() != Some("on") {
        return Ok(fail("请先阅读并同意服务条款与隐私说明".into()));
    }
    if !auth::valid_email(&email) {
        return Ok(fail("邮箱格式不对".into()));
    }
    if let Err(e) = auth::valid_password(&form.password) {
        return Ok(fail(e.to_string()));
    }
    // 确认密码只用来防手滑：不回显、不落库、不进审计。
    if form.password_confirm.is_empty() {
        return Ok(fail("请再输入一次密码".into()));
    }
    if form.password != form.password_confirm {
        return Ok(fail("两次输入的密码不一致".into()));
    }
    let now = chrono::Utc::now().timestamp();
    let row: Option<(String, i64, i64)> =
        sqlx::query_as("SELECT code_hash, expires_at, attempts FROM email_codes WHERE email = ?")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await?;
    let Some((hash, expires_at, attempts)) = row else {
        return Ok(fail("请先获取邮箱验证码".into()));
    };
    if expires_at < now {
        sqlx::query("DELETE FROM email_codes WHERE email = ?")
            .bind(&email)
            .execute(&state.pool)
            .await?;
        return Ok(fail("验证码已过期，请重新获取".into()));
    }
    if hash != auth::token_hash(form.code.trim()) {
        sqlx::query("DELETE FROM email_codes WHERE email = ? AND attempts >= 4")
            .bind(&email)
            .execute(&state.pool)
            .await?;
        sqlx::query("UPDATE email_codes SET attempts = attempts + 1 WHERE email = ?")
            .bind(&email)
            .execute(&state.pool)
            .await?;
        let left = 4i64 - attempts;
        return Ok(fail(if left <= 0 {
            "验证码错误次数太多，已作废，请重新获取".into()
        } else {
            format!("验证码不对（还可以再试 {left} 次）")
        }));
    }

    let tenant =
        match auth::create_tenant_with_plan(&state.pool, &email, &form.password, false, "free")
            .await
        {
            Ok(t) => t,
            Err(e) => return Ok(fail(e.to_string())),
        };
    sqlx::query("DELETE FROM email_codes WHERE email = ?")
        .bind(&email)
        .execute(&state.pool)
        .await?;
    state.login_failures.clear(&format!("code:{email}"));
    let csrf_token = auth::random_token(16);
    let token = auth::create_session(&state.pool, tenant, &csrf_token).await?;
    crate::audit::record(
        &state.pool,
        Some(tenant),
        &email,
        "tenant.register",
        "邮箱验证后自助注册（free 套餐）",
    )
    .await?;
    tracing::info!("自助注册成功: {email}");
    Ok(crate::web::redirect_with_cookie(
        "/",
        auth::cookie_header(
            auth::SESSION_COOKIE,
            &token,
            auth::SESSION_SECS,
            state.config.secure_cookies,
        ),
    ))
}

#[derive(Template)]
#[template(path = "legal.html")]
struct LegalView {
    title: String,
    updated: String,
    body: String,
}

const TERMS: &str = "\
1. 服务内容
TimerBox 云端帮助你按计划自动完成站点签到与运动步数同步。电脑关机时由服务器代为执行。

2. 你的责任
你上传的站点凭据必须属于你自己，或已获得账号所有者的明确授权。不得利用本服务骚扰他人、规避站点的访问限制，或进行违反站点规则的操作。

3. 凭据与安全
凭据只以密文形式保存在服务器上，密钥不与数据放在一起。你可以随时在桌面端关闭云端执行，或在网页上撤销凭据；撤销后密文立即删除。
请不要在来源不明的地方下载桌面端，凭据只在你的设备与服务器之间传输。

4. 执行结果
我们尽力保证按时执行，但不承诺百分之百成功。站点改版、风控、网络故障都可能导致失败。涉及积分、额度等实际权益，请以站点记录为准。

5. 服务变更与终止
我们可能调整、暂停或终止部分功能。你可以随时注销账号，注销后你的任务、运行记录与凭据会被删除。

6. 免责
本服务按「现状」提供。在法律允许的最大范围内，我们对使用本服务造成的间接损失不承担责任。";

const PRIVACY: &str = "\
1. 我们收集什么
账号邮箱与密码（只存哈希）；你主动上传的任务计划（站点域名、执行时间、步数区间）；你开启云端执行时上传的站点凭据（只存密文）；运行记录（结论、时间、余额）；设备名称与最后在线时间。

2. 我们不收集什么
我们不上传你的浏览器历史，不读取站点密码，不读取与执行无关的页面内容。桌面端未配对时不会向服务器发送任何请求。

3. 凭据怎么保护
每个账号一把独立的数据密钥，由服务器主密钥派生；主密钥保存在服务器的密钥文件里，不进数据库。界面上只显示凭据指纹，任何页面与接口都不会回显明文。

4. 数据怎么用
只用于按你的计划执行任务、向你展示结果、以及在出错时通知你。我们不把你的数据卖给任何人，不用于广告或画像。

5. 数据保存多久
运行记录与审计日志默认长期保存，你可以随时导出或注销账号删除全部数据。凭据在你撤销或关闭云端执行时立即删除。

6. 第三方服务
执行任务时，你的凭据会直接发往对应站点（例如你签到的站点、Zepp Life）。这些站点有自己的隐私条款，请自行阅读。

7. 你的权利
你可以随时导出自己的数据、关闭云端执行、撤销凭据、注销账号。";

async fn terms() -> Response {
    legal("服务条款", TERMS)
}

async fn privacy() -> Response {
    legal("隐私说明", PRIVACY)
}

fn legal(title: &str, body: &str) -> Response {
    match (LegalView {
        title: title.to_string(),
        updated: "2026-12-12".to_string(),
        body: body.to_string(),
    })
    .render()
    {
        Ok(html) => axum::response::Html(html).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response(),
    }
}
