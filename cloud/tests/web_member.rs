mod common;

use common::*;
use timerbox_cloud::{membership::Tier, membership_ops, notices};

struct Browser {
    app: Router,
    cookie: String,
    csrf: String,
}

impl Browser {
    async fn login(t: &T) -> Self {
        let (session, csrf) = login(t).await;
        Self {
            app: t.app.clone(),
            cookie: format!("tb_session={session}; tb_csrf={csrf}"),
            csrf,
        }
    }

    async fn request(&self, path: &str, data: Value) -> Response<Body> {
        let mut req = Request::builder()
            .uri(path)
            .header(header::COOKIE, &self.cookie);
        if !self.csrf.is_empty() {
            req = req.header("x-csrf-token", &self.csrf);
        }
        let req = if data.is_null() {
            req.body(Body::empty())
        } else {
            req.method("POST")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(data.to_string()))
        };
        send(&self.app, req.unwrap()).await
    }

    async fn api(&self, path: &str, data: Value) -> Value {
        let res = self.request(path, data).await;
        let status = res.status();
        let text = body_text(res).await;
        assert_eq!(status, StatusCode::OK, "{path} {text}");
        serde_json::from_str(&text).unwrap()
    }
}

#[tokio::test]
async fn web_member_requires_session_and_csrf_without_changing_app_auth() {
    let t = setup().await;
    let mut b = Browser::login(&t).await;
    let html = body_text(b.request("/member", Value::Null).await).await;
    assert!(html.contains("/member.js") && html.contains(&b.csrf));
    assert_eq!(
        b.request("/api/app/membership", Value::Null).await.status(),
        StatusCode::UNAUTHORIZED
    );
    for token in ["", "wrong"] {
        b.csrf = token.into();
        assert_eq!(
            b.request("/web/membership", Value::Null).await.status(),
            StatusCode::FORBIDDEN
        );
        for path in [
            "/web/notices/read-all",
            "/web/referrals/code",
            "/web/membership/redeem",
            "/web/billing/orders",
        ] {
            assert_eq!(
                b.request(path, json!({})).await.status(),
                StatusCode::FORBIDDEN
            );
        }
    }
    b.cookie.clear();
    assert_eq!(
        b.request("/member", Value::Null).await.status(),
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        b.request("/web/notices", Value::Null).await.status(),
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn web_order_replay_cancel_and_redeem_preview() {
    let t = setup().await;
    let b = Browser::login(&t).await;
    assert!(b.api("/web/membership/plans", Value::Null).await["plans"].is_array());
    assert!(b.api("/web/referrals", Value::Null).await["relations"].is_array());
    let input = json!({"tier":"plus","months":1,"idem_key":"web-retry"});
    let order = b.api("/web/billing/orders", input.clone()).await;
    assert_eq!(order["status"], "pending");
    assert_eq!(
        order["order_no"],
        b.api("/web/billing/orders", input).await["order_no"]
    );
    let path = format!(
        "/web/billing/orders/{}",
        order["order_no"].as_str().unwrap()
    );
    b.api(&format!("{path}/cancel"), json!({})).await;
    assert_eq!(b.api(&path, Value::Null).await["status"], "cancelled");
    assert_eq!(
        b.api("/web/billing/orders", Value::Null).await["orders"][0]["status"],
        "cancelled"
    );

    let codes = membership_ops::create_code_batch(
        &t.pool,
        membership_ops::CodeBatch {
            operator: "admin",
            tier: Tier::Plus,
            months: 1,
            days: 0,
            count: 1,
            expires_at: chrono::Utc::now().timestamp() + 3600,
            note: "web",
        },
    )
    .await
    .unwrap();
    let code = json!({"code":codes[0]});
    let preview = b.api("/web/membership/redeem/preview", code.clone()).await;
    assert_eq!(preview["already_redeemed"], false);
    assert_eq!(b.api("/web/membership", Value::Null).await["tier"], "free");
    assert_eq!(
        b.api("/web/membership/redeem", code.clone()).await["already_redeemed"],
        false
    );
    assert_eq!(
        b.api("/web/membership/redeem", code).await["already_redeemed"],
        true
    );
    assert!(b.api("/web/membership/history", Value::Null).await["items"].is_array());
}

#[tokio::test]
async fn web_member_invite_page_exposes_clear_flow_and_sharing_controls() {
    let t = setup().await;
    let b = Browser::login(&t).await;
    let response = b.request("/member.js", Value::Null).await;
    assert_eq!(response.status(), StatusCode::OK);
    let script = body_text(response).await;
    for phrase in [
        "分享邀请链接",
        "复制邀请链接",
        "邀请流程",
        "好友仍可领取自己的注册福利",
        "本月奖励名额使用情况",
        "等待好友首次绑定设备或完成云端任务",
    ] {
        assert!(
            script.contains(phrase),
            "missing invite UI content: {phrase}"
        );
    }
}

#[tokio::test]
async fn notice_read_and_read_all_are_tenant_scoped() {
    let t = setup().await;
    let b = Browser::login(&t).await;
    let other = auth::create_tenant(&t.pool, "other@example.com", "password-123", false)
        .await
        .unwrap();
    let mut ids = Vec::new();
    for tenant in [t.tenant, t.tenant, other] {
        ids.push(
            notices::create(&t.pool, tenant.0, "membership", "", "标题", "内容", 123)
                .await
                .unwrap(),
        );
    }
    assert_eq!(b.api("/web/notices", Value::Null).await["unread"], 2);
    for (id, changed) in [(ids[2], false), (ids[0], true), (ids[0], false)] {
        assert_eq!(
            b.api(&format!("/web/notices/{id}/read"), json!({})).await["changed"],
            changed
        );
    }
    assert_eq!(
        b.api("/web/notices/read-all", json!({})).await["changed"],
        1
    );
    assert_eq!(notices::counts(&t.pool, other.0).await.unwrap().unread, 1);
}
