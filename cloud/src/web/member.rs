use super::app_api::AppAuth;
use super::*;
use crate::{web_billing as billing, web_referral as referral};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/member", get(page))
        .route("/member.js", get(script))
        .route(
            "/web/membership",
            get(|s, Member(a)| billing::status(s, AppAuth(a))),
        )
        .route(
            "/web/membership/plans",
            get(|s, Member(a)| billing::plans(s, AppAuth(a))),
        )
        .route(
            "/web/membership/history",
            get(|s, Member(a)| billing::membership_history(s, AppAuth(a))),
        )
        .route(
            "/web/billing/orders",
            get(|s, Member(a)| billing::list_orders(s, AppAuth(a)))
                .post(|s, Member(a), input| billing::create_order(s, AppAuth(a), input)),
        )
        .route(
            "/web/billing/orders/{no}",
            get(|s, Member(a), input| billing::get_order(s, AppAuth(a), input)),
        )
        .route(
            "/web/billing/orders/{no}/cancel",
            post(|s, Member(a), input| billing::cancel_order(s, AppAuth(a), input)),
        )
        .route(
            "/web/membership/redeem/preview",
            post(|s, Member(a), input| billing::redeem_preview(s, AppAuth(a), input)),
        )
        .route(
            "/web/membership/redeem",
            post(|s, Member(a), input| billing::redeem(s, AppAuth(a), input)),
        )
        .route(
            "/web/referrals",
            get(|s, Member(a)| referral::my_referrals(s, AppAuth(a))),
        )
        .route(
            "/web/referrals/code",
            post(|s, Member(a)| referral::ensure_code(s, AppAuth(a))),
        )
        .route(
            "/web/notices",
            get(|s, Member(a)| billing::list_notices(s, AppAuth(a))),
        )
        .route(
            "/web/notices/{id}/read",
            post(|s, Member(a), input| billing::read_notice(s, AppAuth(a), input)),
        )
        .route(
            "/web/notices/read-all",
            post(|s, Member(a)| billing::read_all_notices(s, AppAuth(a))),
        )
}

#[derive(Template)]
#[template(path = "member.html")]
struct MemberPage {
    email: String,
    csrf: String,
    is_admin: bool,
}

async fn page(auth: Auth, Csrf(csrf): Csrf) -> Result<Html<String>, AppError> {
    let page = MemberPage {
        email: auth.email,
        csrf,
        is_admin: auth.is_admin,
    };
    Ok(Html(page.render()?))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../assets/member.js"),
    )
}

// 只在显式注册的 Web 接口转换身份，AppAuth 提取器仍只接受 Bearer。
struct Member(Auth);

impl FromRequestParts<AppState> for Member {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let auth = Auth::from_request_parts(parts, state).await?;
        let Csrf(token) = Csrf::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let supplied = parts
            .headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok());
        if token.is_empty() || supplied != Some(token.as_str()) {
            return Err((
                StatusCode::FORBIDDEN,
                axum::Json(json!({"error":"页面已过期，请重新加载"})),
            )
                .into_response());
        }
        Ok(Member(auth))
    }
}
