//! 开放注册（M7）：邮箱验证码 + 套餐配额 + 防滥用。
//!
//! 注册方式三档：invite（默认）、open、closed，管理员在运维页切换。
//! 开放注册必须先配好系统发信邮箱，否则验证码发不出去。
//!
//! 防滥用：
//! - 同一邮箱 15 分钟内最多发 5 次；
//! - 全站 24 小时最多发 90 封，防止拿注册接口刷别人的邮箱；
//! - 验证码只存哈希，10 分钟有效，错 5 次作废；
//! - 邮箱已注册时不发信，但对外提示一样，不泄露「这个邮箱有没有账号」。

use askama::Template;
use axum::Router;
use axum::extract::{Form, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::auth;
use crate::registration;
use crate::state::AppState;
use crate::web::{AppError, ClientIp, Csrf, IsInsecure, notice};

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
    /// 老用户推荐码（方案 §3.11，来自推荐链接的 `?ref=` 或手动填写）
    referral: String,
    error: String,
    message: String,
    /// 明文连接时为 true，页面上提醒「密码会明文传输」。
    insecure: bool,
}

#[allow(clippy::too_many_arguments)]
fn view(
    csrf: String,
    email: String,
    code: String,
    referral: String,
    error: String,
    message: String,
    insecure: bool,
) -> Response {
    match (RegisterView {
        csrf,
        email,
        code,
        referral,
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

async fn register_form(
    State(state): State<AppState>,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    axum::extract::Query(q): axum::extract::Query<CodeQuery>,
) -> Response {
    if !registration::is_open(&state).await {
        return notice("现在没有开放注册。需要账号请联系管理员索取邀请。").into_response();
    }
    view(
        csrf,
        String::new(),
        q.code.unwrap_or_default(),
        q.referral.unwrap_or_default(),
        String::new(),
        String::new(),
        insecure,
    )
}

#[derive(Deserialize, Default)]
struct CodeQuery {
    #[serde(default)]
    code: Option<String>,
    /// 老用户推荐码：推荐链接 `/register?ref=CODE` 带入（方案 §3.11）
    #[serde(default, alias = "ref")]
    referral: Option<String>,
}

#[derive(Deserialize)]
struct SendCodeForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    email: String,
    #[serde(default)]
    referral: String,
}

async fn send_code(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    Form(form): Form<SendCodeForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match registration::send_code(&state, ip, &form.email).await {
        Ok(()) => Ok(view(
            csrf,
            form.email,
            String::new(),
            form.referral,
            String::new(),
            "验证码已发送，10 分钟内有效。没收到请检查垃圾邮件；如果这个邮箱已经注册过，不会收到验证码，请直接登录或找回密码。".into(),
            insecure,
        )),
        Err(registration::CodeError::Closed) => Ok(notice("现在没有开放注册").into_response()),
        Err(e) => Ok((
            e.status(),
            axum::response::Html(
                RegisterView {
                    csrf,
                    email: form.email,
                    code: String::new(),
                    referral: form.referral,
                    error: e.message(),
                    message: String::new(),
                    insecure,
                }
                .render()
                .unwrap_or_default(),
            ),
        )
            .into_response()),
    }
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
    /// 老用户推荐码（可选；无效或不符合条件时不阻止注册）
    #[serde(default)]
    referral: String,
    #[serde(default)]
    terms: Option<String>,
}

async fn register(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    IsInsecure(insecure): IsInsecure,
    Csrf(csrf): Csrf,
    Form(form): Form<RegisterForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    let email = auth::normalize_email(&form.email);
    let signup_ip = ip.map(|a| a.to_string());
    let tenant = match registration::register_account_with(
        &state,
        &form.email,
        &form.code,
        &form.password,
        &form.password_confirm,
        form.terms.as_deref() == Some("on"),
        Some(form.referral.as_str()),
        signup_ip.as_deref(),
    )
    .await
    {
        Ok(t) => t,
        Err(registration::RegisterError::Closed) => {
            return Ok(notice("现在没有开放注册").into_response());
        }
        Err(e) => {
            return Ok(view(
                csrf,
                email,
                String::new(),
                form.referral,
                e.message(),
                String::new(),
                insecure,
            ));
        }
    };
    let csrf_token = auth::random_token(16);
    let token = auth::create_session(&state.pool, tenant, &csrf_token).await?;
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
TimerBox 云端帮助你按计划自动完成站点签到与运动步数同步。电脑关机时由服务器代为执行。启用限时体验后，首次成功托管开始计时，具体权益以云端中心展示为准。到期暂停托管，不自动扣款。本地功能永久免费。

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

桌面端发生前台操作或本机执行时，即使未登录，也会向配置的服务器自动发送活跃日期、周月首次活跃标记、登录分类、本机自动执行标记、操作系统类别与软件版本，用于统计安装量趋势。该请求不带账号、任务内容或固定设备标识。网络传输涉及来源 IP，统计不使用 IP 去重。待发送数据最多重试 48 小时，随机批次号摘要 72 小时后按清理周期删除，长期仅保留汇总数字。

2. 我们不收集什么
我们不上传你的浏览器历史，不读取与执行无关的页面内容。只有在你确认托管时才上传任务需要的授权信息。

3. 凭据怎么保护
每个账号一把独立的数据密钥，由服务器主密钥派生；主密钥保存在服务器的密钥文件里，不进数据库。界面上只显示凭据指纹，任何页面与接口都不会回显明文。

4. 数据怎么用
用于按你的计划执行任务、展示结果、发送通知和核验体验资格。我们不把你的数据卖给任何人，不用于广告或画像。

5. 数据保存多久
运行记录与审计日志默认长期保存，你可以随时导出数据或注销账号。凭据在你撤销时删除。为防止重复领取体验，邮箱及可稳定识别的平台账号采用专用摘要核验，登记后保留 180 天，注销后仍按期清除。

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
        updated: "2026-12-29".to_string(),
        body: body.to_string(),
    })
    .render()
    {
        Ok(html) => axum::response::Html(html).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response(),
    }
}
