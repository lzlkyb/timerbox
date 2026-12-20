//! 方案 §3.11：老用户推荐奖励——推荐码、注册绑定、有效条件达成（首次绑设备或完成云端任务）、
//! 7 天 Starter 奖励顺延、每月 5 人上限、规则锁定、风控撤销与限制、通知与审计。

mod common;

use common::*;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_referral as referral;
use timerbox_cloud::models::TenantId;

async fn body_json(res: Response<Body>) -> Value {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// 非测试邮箱的普通账号（`@example.com` 等测试邮箱不参与推荐）。
async fn member(t: &T, email: &str) -> TenantId {
    auth::create_tenant(&t.pool, email, "password-123", false)
        .await
        .unwrap()
}

/// 造一个带验证码的新邮箱，以 `referral_code` 走 App 注册接口。
async fn register_with_ref(t: &T, email: &str, code: &str, ref_code: &str) -> (StatusCode, Value) {
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES (?, ?, ?, ?, 0) \
         ON CONFLICT(email) DO UPDATE SET code_hash = excluded.code_hash, expires_at = excluded.expires_at, \
           created_at = excluded.created_at, attempts = 0",
    )
    .bind(email)
    .bind(auth::token_hash(code))
    .bind(now + 600)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    let res = send(
        &t.app,
        post_json(
            "/api/app/register",
            json!({
                "email": email,
                "code": code,
                "password": "password-123",
                "terms": true,
                "referral_code": ref_code,
            }),
        ),
    )
    .await;
    let status = res.status();
    (status, body_json(res).await)
}

async fn tenant_id_of(t: &T, email: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM tenants WHERE email = ?")
        .bind(email)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn code_bind_and_achieve_on_first_device_binding() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let inviter = member(&t, "old@mail.test").await;

    let code = referral::ensure_code(&t.pool, inviter, now).await.unwrap();
    assert_eq!(code.len(), 8);
    // 同一个账号重复调用返回同一个码
    assert_eq!(
        referral::ensure_code(&t.pool, inviter, now).await.unwrap(),
        code
    );

    // 新用户带推荐码注册：仍获得注册赠送 1 个月 Starter；关系为 pending
    let (status, _body) =
        register_with_ref(&t, "new1@mail.test", "112233", &code.to_lowercase()).await;
    assert_eq!(status, StatusCode::OK);
    let invitee = tenant_id_of(&t, "new1@mail.test").await;
    let (status_s, reward_s, reward_days, rule_v, tier_s): (String, String, i64, String, String) =
        sqlx::query_as(
            "SELECT status, reward_status, reward_days, rule_version, reward_tier FROM membership_referrals WHERE invitee_id = ?",
        )
        .bind(invitee)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(status_s, "pending");
    assert_eq!(reward_s, "none");
    assert_eq!(reward_days, 7);
    assert_eq!(tier_s, "starter");
    assert_eq!(rule_v, "v1");
    // 新用户福利不受影响：1 个月 Starter 仍在（注册发生在测试的 now 之后）
    assert_eq!(
        membership::effective_tier(
            &t.pool,
            TenantId(invitee),
            chrono::Utc::now().timestamp() + 10
        )
        .await
        .unwrap(),
        Tier::Starter
    );
    // 新用户收到「推荐来源」通知
    let inv_notice: Option<String> =
        sqlx::query_scalar("SELECT title FROM user_notices WHERE tenant_id = ? AND dedup = ?")
            .bind(invitee)
            .bind(format!("referral:invite:{invitee}"))
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    assert_eq!(inv_notice.as_deref(), Some("已通过好友推荐注册"));

    // 新用户注册后就有设备绑定（注册接口会自动连本设备）：这里直接调 device::register
    let dev = timerbox_cloud::device::register(&t.pool, TenantId(invitee), "新用户电脑")
        .await
        .unwrap();
    assert!(dev.token.len() >= 32);
    let rel = referral::on_device_bound(&t.pool, TenantId(invitee), now + 100)
        .await
        .unwrap();
    // device::register 只是设备层，不触发达成；这里由 on_device_bound 显式达成
    assert!(rel.is_some());

    let row: (String, String, String, String, i64, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT status, achievement_by, reward_status, risk_status, reward_days, reward_start_at, reward_end_at \
         FROM membership_referrals WHERE invitee_id = ?",
    )
    .bind(invitee)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(row.0, "achieved");
    assert_eq!(row.1, "device");
    assert_eq!(row.2, "granted");
    assert_eq!(row.3, "clean");
    assert_eq!(row.4, 7);
    let (start, end) = (row.5.unwrap(), row.6.unwrap());
    assert_eq!(end - start, 7 * 86_400);
    // 邀请人没有有效会员：从发放时刻（now+100）开始
    assert_eq!(start, now + 100);

    // 订阅以 referral 来源入账，接续邀请人当前有效期末
    let (source, source_ref, ends): (String, String, i64) = sqlx::query_as(
        "SELECT source, source_ref, ends_at FROM subscriptions WHERE tenant_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(source, "referral");
    assert!(source_ref.starts_with("referral:"));
    assert_eq!(ends, end);
    // 会员流水有 referral 记录
    let ev: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM membership_events WHERE tenant_id = ? AND kind = 'referral' AND days = 7",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(ev, 1);
    // 邀请人通知 + 审计
    let notice: Option<(String, String)> =
        sqlx::query_as("SELECT title, body FROM user_notices WHERE tenant_id = ? AND dedup = ?")
            .bind(inviter.0)
            .bind(format!(
                "referral:reward:{}",
                sqlx::query_scalar::<_, i64>(
                    "SELECT id FROM membership_referrals WHERE invitee_id = ?"
                )
                .bind(invitee)
                .fetch_one(&t.pool)
                .await
                .unwrap()
            ))
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    let (title, body) = notice.expect("邀请人应收到推荐奖励通知");
    assert_eq!(title, "好友已完成有效注册，已获得 7 天 Starter");
    assert!(body.contains("首次绑定设备"), "{body}");
    let audit: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'membership.referral.reward'",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(audit, 1);

    // 重复达成：不再发放
    let again = referral::on_device_bound(&t.pool, TenantId(invitee), now + 200)
        .await
        .unwrap();
    assert!(again.is_none());
    let subs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'referral'",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(subs, 1);
}

#[tokio::test]
async fn second_achiever_queues_after_active_membership_end_and_cloud_task_achieves() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let inviter = member(&t, "old@mail.test").await;
    // 邀请人已有有效 Plus 订阅：奖励从该有效期末顺延
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
         VALUES (?, 'plus', 'active', 'grant', 'seed', ?, ?, ?)",
    )
    .bind(inviter.0)
    .bind(now - 100)
    .bind(now + 10 * 86_400)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();

    let code = referral::ensure_code(&t.pool, inviter, now).await.unwrap();
    let invitee = member(&t, "new2@mail.test").await;
    // 直接绑定（与注册流程同函数）
    assert!(
        referral::bind_on_register(&t.pool, invitee, &code, Some("1.2.3.4"), now)
            .await
            .unwrap()
    );
    // 已绑定过：再绑不创建新关系
    assert!(
        !referral::bind_on_register(&t.pool, invitee, &code, Some("1.2.3.4"), now)
            .await
            .unwrap()
    );
    // 有效条件二：完成一次云端任务
    assert!(
        referral::on_cloud_task_done(&t.pool, invitee, now + 50)
            .await
            .unwrap()
            .is_some()
    );
    let (start, end): (i64, i64) = sqlx::query_as(
        "SELECT starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'referral'",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(start, now + 10 * 86_400, "接续当前会员有效期末");
    assert_eq!(end - start, 7 * 86_400);
    let by: String =
        sqlx::query_scalar("SELECT achievement_by FROM membership_referrals WHERE invitee_id = ?")
            .bind(invitee.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(by, "cloud_task");
}

#[tokio::test]
async fn monthly_limit_is_five_and_rules_are_locked_per_relation() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let inviter = member(&t, "old@mail.test").await;
    let code = referral::ensure_code(&t.pool, inviter, now).await.unwrap();

    // 先建 7 条关系（都在规则修改前，锁定 5 人上限）
    let mut invitees = Vec::new();
    for i in 0..7 {
        let u = member(&t, &format!("u{i}@mail.test")).await;
        assert!(
            referral::bind_on_register(&t.pool, u, &code, Some("1.2.3.4"), now)
                .await
                .unwrap()
        );
        invitees.push(u);
    }
    // 管理员改规则：每月只能奖励 1 人、每人 3 天——只影响之后新建立的关系
    let rule = referral::admin_set_rule(&t.pool, "admin@mail.test", 1, 3)
        .await
        .unwrap();
    assert_eq!(rule.monthly_limit, 1);
    assert_eq!(rule.days, 3);

    let mut granted = 0;
    let mut limited = 0;
    for (i, u) in invitees.iter().enumerate() {
        referral::on_device_bound(&t.pool, *u, now + 100 + i as i64)
            .await
            .unwrap();
        let rs: String = sqlx::query_scalar(
            "SELECT reward_status FROM membership_referrals WHERE invitee_id = ?",
        )
        .bind(u.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
        if rs == "granted" {
            granted += 1;
            assert_eq!(rs, "granted");
        } else if rs == "limit_reached" {
            limited += 1;
        }
    }
    assert_eq!(granted, 5, "锁定的月上限是 5 人");
    assert_eq!(limited, 2);
    // 锁定的 7 天（不是改规则后的 3 天）
    let days: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT reward_days FROM membership_referrals WHERE inviter_id = ? ORDER BY reward_days",
    )
    .bind(inviter.0)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(days, vec![7]);
    let subs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'referral'",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(subs, 5);
    // 超出上限时有通知
    let limit_notices: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_notices WHERE tenant_id = ? AND dedup LIKE 'referral:limit:%'",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(limit_notices, 2);

    // 下个自然月：新达成的推荐重新计数并获得奖励（新规则 1 人 / 3 天）
    let next_month = referral::month_window("Asia/Shanghai", now).1 + 3600;
    let u8 = member(&t, "u8@mail.test").await;
    assert!(
        referral::bind_on_register(&t.pool, u8, &code, None, next_month)
            .await
            .unwrap()
    );
    let locked: (i64, i64) = sqlx::query_as(
        "SELECT monthly_limit, reward_days FROM membership_referrals WHERE invitee_id = ?",
    )
    .bind(u8.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(locked, (1, 3), "新关系锁定修改后的规则");
    referral::on_device_bound(&t.pool, u8, next_month + 10)
        .await
        .unwrap();
    let (rs, start, end): (String, i64, i64) = sqlx::query_as(
        "SELECT reward_status, reward_start_at, reward_end_at FROM membership_referrals WHERE invitee_id = ?",
    )
    .bind(u8.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(rs, "granted");
    assert_eq!(end - start, 3 * 86_400);

    // 当月第二个人达成：受新关系锁定的 1 人上限限制
    let u9 = member(&t, "u9@mail.test").await;
    assert!(
        referral::bind_on_register(&t.pool, u9, &code, None, next_month)
            .await
            .unwrap()
    );
    referral::on_device_bound(&t.pool, u9, next_month + 20)
        .await
        .unwrap();
    let rs9: String =
        sqlx::query_scalar("SELECT reward_status FROM membership_referrals WHERE invitee_id = ?")
            .bind(u9.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(rs9, "limit_reached");
}

#[tokio::test]
async fn invalid_codes_and_ineligible_accounts_do_not_block_registration() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let u = member(&t, "plain@mail.test").await;

    // 无效码 / 长度不对 / 自邀：都不建关系、不报错
    assert!(
        !referral::bind_on_register(&t.pool, u, "BADCODE1", None, now)
            .await
            .unwrap()
    );
    assert!(
        !referral::bind_on_register(&t.pool, u, "", None, now)
            .await
            .unwrap()
    );
    let code = referral::ensure_code(&t.pool, u, now).await.unwrap();
    assert!(
        !referral::bind_on_register(&t.pool, u, &code, None, now)
            .await
            .unwrap(),
        "不能邀请自己"
    );

    // 管理员 / 测试邮箱账号不能生成推荐码
    let admin = auth::create_tenant(&t.pool, "boss@mail.test", "password-123", true)
        .await
        .unwrap();
    assert!(referral::ensure_code(&t.pool, admin, now).await.is_err());
    let fake = auth::create_tenant(&t.pool, "tester@example.com", "password-123", false)
        .await
        .unwrap();
    assert!(referral::ensure_code(&t.pool, fake, now).await.is_err());

    // 注册接口带无效推荐码：照常建号（200），只是没有推荐关系
    let (status, body) = register_with_ref(&t, "newbie@mail.test", "654321", "NOPE1234").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["email"], "newbie@mail.test");
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM membership_referrals WHERE invitee_id = ?")
            .bind(tenant_id_of(&t, "newbie@mail.test").await)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(n, 0);

    // 会员开关关闭：带有效码也不建立关系
    settings::set(&t.pool, membership::ENABLED, "0")
        .await
        .unwrap();
    let u2 = member(&t, "plain2@mail.test").await;
    assert!(
        !referral::bind_on_register(&t.pool, u2, &code, None, now)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn revoke_recovers_unused_reward_blocks_inviter_and_allows_appeal() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let inviter = member(&t, "old@mail.test").await;
    let code = referral::ensure_code(&t.pool, inviter, now).await.unwrap();
    let invitee = member(&t, "cheat@mail.test").await;
    assert!(
        referral::bind_on_register(&t.pool, invitee, &code, Some("9.9.9.9"), now)
            .await
            .unwrap()
    );
    referral::on_device_bound(&t.pool, invitee, now + 60)
        .await
        .unwrap();
    let rel_id: i64 =
        sqlx::query_scalar("SELECT id FROM membership_referrals WHERE invitee_id = ?")
            .bind(invitee.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();

    // 不填原因：拒绝
    assert!(
        referral::admin_revoke(&t.pool, "admin", rel_id, " ", now + 100)
            .await
            .is_err()
    );
    // 撤销：收回未使用的 7 天，关系变 revoked，账号被限制参与
    let out = referral::admin_revoke(&t.pool, "admin", rel_id, "虚假推荐", now + 3600)
        .await
        .unwrap();
    assert_eq!(out["revoked_days"], 7);
    assert_eq!(out["flagged_tenant_id"], inviter.0);
    let (sub_status, rel_risk, rel_reward): (String, String, String) = sqlx::query_as(
        "SELECT s.status, r.risk_status, r.reward_status FROM subscriptions s \
         JOIN membership_referrals r ON r.id = ? \
         WHERE s.tenant_id = ? AND s.source = 'referral'",
    )
    .bind(rel_id)
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(sub_status, "suspended");
    assert_eq!(rel_risk, "revoked");
    assert_eq!(rel_reward, "revoked");
    assert_eq!(
        membership::effective_tier(&t.pool, inviter, now + 7200)
            .await
            .unwrap(),
        Tier::Free,
        "未使用的推荐奖励被收回"
    );
    // 调整流水保留：days=-7
    let (kind, days, reason): (String, i64, String) = sqlx::query_as(
        "SELECT kind, days, reason FROM membership_events WHERE tenant_id = ? AND kind = 'adjust' ORDER BY id DESC LIMIT 1",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(kind, "adjust");
    assert_eq!(days, -7);
    assert!(reason.contains("虚假推荐"), "{reason}");
    // 记录不删除，关系行仍在
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM membership_referrals WHERE id = ?")
        .bind(rel_id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    // 通知原因
    let notice: Option<(String, String)> =
        sqlx::query_as("SELECT title, body FROM user_notices WHERE tenant_id = ? AND dedup = ?")
            .bind(inviter.0)
            .bind(format!("referral:revoke:{rel_id}"))
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    let (title, body) = notice.unwrap();
    assert_eq!(title, "推荐奖励已撤销");
    assert!(
        body.contains("虚假推荐") && body.contains("收回尚未使用的 7 天"),
        "{body}"
    );

    // 账号被限制：不能生成新推荐码；摘要里 flagged=true
    assert!(
        referral::ensure_code(&t.pool, inviter, now + 5000)
            .await
            .is_err()
    );
    let sum = referral::summary(&t.pool, inviter, "https://example.test", now + 5000)
        .await
        .unwrap();
    assert_eq!(sum["eligible"], false);
    assert_eq!(sum["flagged"], true);

    // 重复撤销：拒绝
    assert!(
        referral::admin_revoke(&t.pool, "admin", rel_id, "再来一次", now + 6000)
            .await
            .is_err()
    );

    // 被限制账号的待达成关系：达成时直接拦截，不发奖励
    let u2 = member(&t, "pending@mail.test").await;
    // 先解除限制绑一条，再限制，再达成
    referral::admin_flag(&t.pool, "admin", inviter.0, false, "", now + 6100)
        .await
        .unwrap();
    assert!(
        referral::ensure_code(&t.pool, inviter, now + 6200)
            .await
            .is_ok()
    );
    // 已绑定的关系（来自原 code）——直接用原推荐码再绑一个待达成关系
    assert!(
        referral::bind_on_register(&t.pool, u2, &code, None, now + 6300)
            .await
            .unwrap()
    );

    // 被限制账号提交申诉
    referral::admin_flag(
        &t.pool,
        "admin",
        inviter.0,
        true,
        "批量虚假推荐",
        now + 6400,
    )
    .await
    .unwrap();
    assert!(
        referral::admin_flag(&t.pool, "admin", inviter.0, true, " ", now + 6400)
            .await
            .is_err()
    );
    // 恢复限制前先测申诉：被限制状态下提交申诉
    referral::admin_flag(&t.pool, "admin", inviter.0, false, "", now + 6500)
        .await
        .unwrap();
    referral::admin_flag(
        &t.pool,
        "admin",
        inviter.0,
        true,
        "批量虚假推荐",
        now + 6500,
    )
    .await
    .unwrap();
    referral::submit_appeal(
        &t.pool,
        inviter,
        "old@mail.test",
        "朋友真实注册，非虚假",
        now + 6600,
    )
    .await
    .unwrap();
    let (appeal_note, appealed_at): (String, i64) =
        sqlx::query_as("SELECT appeal_note, appealed_at FROM referral_flags WHERE tenant_id = ?")
            .bind(inviter.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(appeal_note, "朋友真实注册，非虚假");
    assert_eq!(appealed_at, now + 6600);
    // 没被限制的账号提交申诉 → 报错
    assert!(
        referral::submit_appeal(&t.pool, u2, "pending@mail.test", "x", now + 6700)
            .await
            .is_err()
    );

    // 达成时命中限制：rejected + blocked
    let out = referral::on_device_bound(&t.pool, u2, now + 6800)
        .await
        .unwrap();
    let row = out.expect("关系行应被标记为拦截");
    assert_eq!(row.status, "rejected");
    assert_eq!(row.reward_status, "blocked");
    assert_eq!(row.risk_status, "blocked");
    assert!(row.risk_reason.contains("限制参与"), "{}", row.risk_reason);
    let subs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'referral'",
    )
    .bind(inviter.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(subs, 1, "被拦截的关系不发放新的推荐订阅");
}

#[tokio::test]
async fn referral_routes_and_admin_overview() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let inviter = member(&t, "old@mail.test").await;
    let inviter_token = app_login(&t.app, "old@mail.test", "password-123").await;
    let admin = auth::create_tenant(&t.pool, "boss@mail.test", "password-123", true)
        .await
        .unwrap();
    let _ = admin;
    let admin_token = app_login(&t.app, "boss@mail.test", "password-123").await;

    let auth_get = |uri: String, token: &str| {
        Request::builder()
            .method("GET")
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let auth_post = |uri: String, token: &str, body: Value| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::from(body.to_string()))
            .unwrap()
    };

    // 初始：没有推荐码，eligible=true
    let res = send(
        &t.app,
        auth_get("/api/app/referrals".into(), &inviter_token),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["eligible"], true);
    assert!(body["code"].is_null());
    assert_eq!(body["stats"]["invited"], 0);
    assert_eq!(body["rule"]["monthly_limit"], 5);
    assert_eq!(body["rule"]["days"], 7);
    assert_eq!(body["rule"]["tier"], "starter");

    // 生成推荐码：返回 code 与推荐链接
    let res = send(
        &t.app,
        auth_post("/api/app/referrals/code".into(), &inviter_token, json!({})),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let code = body["code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 8);
    assert!(
        body["link"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/register?ref={code}"))
    );

    // 新用户通过推荐链接注册 → 关系建立
    let (status, _) = register_with_ref(&t, "new@mail.test", "778899", &code).await;
    assert_eq!(status, StatusCode::OK);
    let _invitee = tenant_id_of(&t, "new@mail.test").await;
    // 首次绑定设备：走 App 接口 register_device → 触发达成
    let invitee_token = app_login(&t.app, "new@mail.test", "password-123").await;
    let res = send(
        &t.app,
        auth_post(
            "/api/app/devices".into(),
            &invitee_token,
            json!({"name": "新用户电脑"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let dev_body = body_json(res).await;
    assert!(dev_body["token"].as_str().unwrap().len() >= 32);

    // 推荐页统计更新
    let res = send(
        &t.app,
        auth_get("/api/app/referrals".into(), &inviter_token),
    )
    .await;
    let body = body_json(res).await;
    assert_eq!(body["stats"]["invited"], 1);
    assert_eq!(body["stats"]["achieved"], 1);
    assert_eq!(body["stats"]["rewarded"], 1);
    assert_eq!(body["stats"]["remaining_this_month"], 4);
    assert_eq!(body["stats"]["total_reward_days"], 7);
    assert_eq!(body["relations"][0]["reward_status"], "granted");
    assert!(
        body["relations"][0]["invitee"]
            .as_str()
            .unwrap()
            .starts_with("n***@")
    );

    // 管理端：普通用户 403；管理员 200
    let res = send(
        &t.app,
        auth_get("/api/app/admin/referrals".into(), &inviter_token),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(
        &t.app,
        auth_get("/api/app/admin/referrals".into(), &admin_token),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["stats"]["total"], 1);
    assert_eq!(body["stats"]["granted"], 1);
    assert_eq!(body["relations"][0]["inviter"], "old@mail.test");
    assert_eq!(body["relations"][0]["invitee"], "new@mail.test");
    assert_eq!(body["relations"][0]["signup_ip_hint"], false);

    // 管理员改规则：非法值 400，正常值 200
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/referrals/rule".into(),
            &admin_token,
            json!({"monthly_limit": 999, "reward_days": 7}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/referrals/rule".into(),
            &admin_token,
            json!({"monthly_limit": 3, "reward_days": 10}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["rule"]["monthly_limit"], 3);
    assert_eq!(body["rule"]["days"], 10);

    // 撤销：必须填原因
    let rel_id = body_json(
        send(
            &t.app,
            auth_get("/api/app/referrals".into(), &inviter_token),
        )
        .await,
    )
    .await["relations"][0]["id"]
        .as_i64()
        .unwrap();
    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/admin/referrals/{rel_id}/revoke"),
            &admin_token,
            json!({"note": ""}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/admin/referrals/{rel_id}/revoke"),
            &admin_token,
            json!({"note": "异常注册"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let out = body_json(res).await;
    assert_eq!(out["revoked_days"], 7);
    // 普通用户不能撤销
    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/admin/referrals/{rel_id}/revoke"),
            &inviter_token,
            json!({"note": "x"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 被限制账号提交申诉接口
    let res = send(
        &t.app,
        auth_post(
            "/api/app/referrals/appeal".into(),
            &inviter_token,
            json!({"note": "情况说明"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        auth_get("/api/app/referrals".into(), &inviter_token),
    )
    .await;
    let body = body_json(res).await;
    assert_eq!(body["flagged"], true);
    assert_eq!(body["appeal_note"], "情况说明");
    assert_eq!(body["eligible"], false);

    // 风控名单出现在管理端视图；解除限制后恢复
    let res = send(
        &t.app,
        auth_get("/api/app/admin/referrals".into(), &admin_token),
    )
    .await;
    let body = body_json(res).await;
    assert_eq!(body["flags"][0]["email"], "old@mail.test");
    assert_eq!(body["flags"][0]["appeal_note"], "情况说明");
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/referrals/unflag".into(),
            &admin_token,
            json!({"tenant_id": inviter.0, "reason": ""}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(referral::ensure_code(&t.pool, inviter, now).await.is_ok());
}

#[tokio::test]
async fn web_register_accepts_referral_from_link_and_form() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let inviter = member(&t, "old@mail.test").await;
    let code = referral::ensure_code(&t.pool, inviter, now).await.unwrap();

    // 推荐链接 /register?ref=CODE：表单里自动带回推荐码
    let res = send(
        &t.app,
        Request::builder()
            .uri(format!("/register?ref={code}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(html.contains(&code), "推荐码应回显到注册页");
    assert!(html.contains("推荐码"));

    // 网页表单注册：需要 CSRF 与验证码
    let email = "webnew@mail.test";
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES (?, ?, ?, ?, 0)",
    )
    .bind(email)
    .bind(auth::token_hash("445566"))
    .bind(now + 600)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    // 先拿 CSRF Cookie（中间件会对 GET 设置）
    let res = send(
        &t.app,
        Request::builder()
            .uri("/register")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, auth::CSRF_COOKIE).expect("注册页应下发 CSRF cookie");
    let body = format!(
        "_csrf={csrf}&email={email}&code=445566&password=password-123&password_confirm=password-123&referral={code}&terms=on"
    );
    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/register")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("{}={csrf}", auth::CSRF_COOKIE))
            .body(Body::from(body))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER, "网页注册成功应跳转");
    let invitee = tenant_id_of(&t, email).await;
    let inviter_of: i64 =
        sqlx::query_scalar("SELECT inviter_id FROM membership_referrals WHERE invitee_id = ?")
            .bind(invitee)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(inviter_of, inviter.0);
}

async fn app_login(app: &Router, email: &str, password: &str) -> String {
    let res = send(
        app,
        post_json(
            "/api/app/login",
            json!({"email": email, "password": password}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    body["token"].as_str().unwrap().to_string()
}
