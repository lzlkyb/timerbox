//! 第一刀验收：会员档位表、历史 pro/invite 迁移、有效权益计算与会员开关。
//!
//! 覆盖 `docs/云端付费会员制方案.md` §3.10（历史用户迁移）与 §11 第二阶段首刀：
//! - 迁移可重跑（空库 + 重复执行）
//! - 旧 `pro`/`invite` 必须先迁成 `legacy_pro`/`legacy_invite`，新 `pro` 才能安全使用
//! - 未知套餐按 Free，不落入宽松默认
//! - 会员开关关闭时 Free 沿用旧额度（10 任务 / 5 凭据），打开后按新方案（1 任务 / 3 账号）
//! - 永久权益仅限管理员；普通用户只认有效订阅

mod common;

use common::*;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::{db, quota, settings};

struct Ctx {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
}

async fn setup() -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("m.db")).await.unwrap();
    Ctx { _dir: dir, pool }
}

async fn insert_tenant(pool: &SqlitePool, email: &str, plan: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO tenants (email,password_hash,plan,created_at) VALUES (?, 'x', ?, 0) RETURNING id",
    )
    .bind(email)
    .bind(plan)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn migrations_create_membership_tables_and_seed_plans() {
    let Ctx { _dir, pool } = setup().await;
    for table in [
        "membership_plans",
        "subscriptions",
        "membership_events",
        "billing_orders",
        "payment_events",
        "billing_unmatched_transactions",
        "billing_refunds",
        "cloud_usage_reservations",
        "membership_grants",
        "membership_codes",
        "membership_code_redemptions",
    ] {
        let (n,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?")
                .bind(table)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 1, "缺表 {table}");
    }
    // 默认档位已写入：五档 + 两个历史档
    let tiers: Vec<String> = sqlx::query_scalar(
        "SELECT tier FROM membership_plans WHERE enabled = 1 ORDER BY sort_order",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        tiers,
        [
            "free",
            "starter",
            "plus",
            "pro",
            "legacy_pro",
            "max",
            "legacy_invite"
        ]
    );
    let (name, sub, price): (String, String, i64) = sqlx::query_as(
        "SELECT display_name, subtitle, monthly_price FROM membership_plans WHERE tier='plus'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (name.as_str(), sub.as_str(), price),
        ("Plus", "个人版", 690)
    );
    // 迁移 0035 回填 / 种子写入的云端 AI 次数（人工支持已废弃不再承诺，字段保留 0）
    let limits: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT tier, ai_daily_limit, support_hours FROM membership_plans ORDER BY sort_order",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        limits,
        vec![
            ("free".to_string(), 30, 0),
            ("starter".to_string(), 80, 0),
            ("plus".to_string(), 200, 0),
            ("pro".to_string(), 400, 0),
            ("legacy_pro".to_string(), 300, 0),
            ("max".to_string(), 800, 0),
            ("legacy_invite".to_string(), 500, 0),
        ]
    );

    // 重复跑迁移与种子不报错、不重复
    db::run_migrations(&pool).await.unwrap();
    membership::seed_plans(&pool).await.unwrap();
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM membership_plans")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 7);
}

#[tokio::test]
async fn legacy_plan_migration_moves_pro_and_invite() {
    let Ctx { _dir, pool } = setup().await;
    // 模拟迁移前的历史数据：旧 pro（预留 50 任务档）与旧 invite（最宽档）
    let old_pro = insert_tenant(&pool, "pro@example.com", "pro").await;
    let old_invite = insert_tenant(&pool, "invite@example.com", "invite").await;
    let free = insert_tenant(&pool, "free@example.com", "free").await;

    // 重跑迁移 SQL（迁移文件已在 connect 时执行，这里验证其效果对存量数据也成立）
    sqlx::query("UPDATE tenants SET plan = 'legacy_pro' WHERE plan = 'pro'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tenants SET plan = 'legacy_invite' WHERE plan = 'invite'")
        .execute(&pool)
        .await
        .unwrap();

    let plan_of = |id: i64| {
        let pool = pool.clone();
        async move {
            let p: String = sqlx::query_scalar("SELECT plan FROM tenants WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            p
        }
    };
    assert_eq!(plan_of(old_pro).await, "legacy_pro");
    assert_eq!(plan_of(old_invite).await, "legacy_invite");
    assert_eq!(plan_of(free).await, "free", "free 不受影响");

    // 保留历史数据供审计，但普通用户不能凭旧套餐获得永久权益。
    for id in [old_pro, old_invite, free] {
        let tenant = timerbox_cloud::models::TenantId(id);
        assert_eq!(
            membership::effective_tier(&pool, tenant, 0).await.unwrap(),
            Tier::Free
        );
    }
}

#[tokio::test]
async fn permanent_access_follows_admin_role_and_not_plan_or_subscription() {
    use timerbox_cloud::{membership_downgrade, membership_report, models::TenantId};
    let Ctx { _dir, pool } = setup().await;
    let now = 1_800_000_000;
    let tenant = TenantId(insert_tenant(&pool, "old@example.com", "invite").await);
    settings::set(&pool, membership::ENABLED, "1")
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,status,source,source_ref,starts_at,ends_at,created_at) \
         VALUES (?, 'legacy_invite','active','legacy','old',1,2000000000,1)",
    )
    .bind(tenant.0).execute(&pool).await.unwrap();
    for admin in [false, true, false] {
        sqlx::query("UPDATE tenants SET is_admin = ? WHERE id = ?")
            .bind(admin)
            .bind(tenant.0)
            .execute(&pool)
            .await
            .unwrap();
        let expected = if admin {
            Tier::LegacyInvite
        } else {
            Tier::Free
        };
        assert_eq!(
            membership::effective_tier(&pool, tenant, now)
                .await
                .unwrap(),
            expected
        );
        assert_eq!(
            membership_report::tenant_tiers(&pool, now).await.unwrap()[&tenant.0],
            (expected, None)
        );
        assert_eq!(
            membership_downgrade::expiry_impact(&pool, tenant, now)
                .await
                .unwrap()
                .tier,
            expected.as_str()
        );
        assert_eq!(
            membership_report::business_stats(&pool, now)
                .await
                .unwrap()
                .legacy,
            i64::from(admin)
        );
    }
}

#[tokio::test]
async fn offline_legacy_tasks_are_reconciled_before_scheduling() {
    use timerbox_cloud::membership_downgrade::reconcile_legacy_tasks;
    let Ctx { _dir, pool } = setup().await;
    settings::set(&pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let id = insert_tenant(&pool, "offline@example.com", "legacy_invite").await;
    for name in ["a", "b"] {
        sqlx::query(
            "INSERT INTO tasks (tenant_id,local_id,kind,name,schedule_json,executor,created_at,updated_at) \
             VALUES (?,?,'zepp-step',?,'{}','cloud',0,0)",
        )
        .bind(id).bind(name).bind(name).execute(&pool).await.unwrap();
    }
    for admin in [false, false, true] {
        sqlx::query("UPDATE tenants SET is_admin=? WHERE id=?")
            .bind(admin)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        reconcile_legacy_tasks(&pool, 1_800_000_000).await.unwrap();
        let paused: Vec<bool> =
            sqlx::query_scalar("SELECT paused FROM tasks WHERE tenant_id=? ORDER BY name")
                .bind(id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(paused, [false, !admin]);
    }
}

#[tokio::test]
async fn unknown_plan_never_gets_wide_default() {
    let Ctx { _dir, pool } = setup().await;
    let id = insert_tenant(&pool, "weird@example.com", "enterprise_unlimited").await;
    let tier = membership::effective_tier(&pool, timerbox_cloud::models::TenantId(id), 0)
        .await
        .unwrap();
    assert_eq!(tier, Tier::Free);
    assert_eq!(tier.limits().tasks, 1);
    assert_eq!(quota::limits("enterprise_unlimited").tasks, 1);
    // 缺租户记录（查询不到）也按 Free
    let missing = membership::effective_tier(&pool, timerbox_cloud::models::TenantId(9999), 0)
        .await
        .unwrap();
    assert_eq!(missing, Tier::Free);
}

#[tokio::test]
async fn ordinary_tenant_only_gets_active_subscription() {
    let Ctx { _dir, pool } = setup().await;
    let tenant =
        timerbox_cloud::models::TenantId(insert_tenant(&pool, "a@example.com", "free").await);
    let now = 1_800_000_000_i64;

    // 无订阅：免费版
    assert_eq!(
        membership::effective_tier(&pool, tenant, now)
            .await
            .unwrap(),
        Tier::Free
    );

    // 有效 Starter 订阅：取较大者 Starter
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,status,source,source_ref,starts_at,ends_at,created_at) \
         VALUES (?,'starter','active','grant','launch',?,?,?)",
    )
    .bind(tenant.0)
    .bind(now - 100)
    .bind(now + 100)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        membership::effective_tier(&pool, tenant, now)
            .await
            .unwrap(),
        Tier::Starter
    );

    // 过期订阅不生效
    assert_eq!(
        membership::effective_tier(&pool, tenant, now + 200)
            .await
            .unwrap(),
        Tier::Free
    );

    // 静态套餐没有到期时间，不能盖过限时订阅。
    let pro = timerbox_cloud::models::TenantId(insert_tenant(&pool, "p@example.com", "pro").await);
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,status,source,source_ref,starts_at,ends_at,created_at) \
         VALUES (?,'starter','active','grant','x',?,?,?)",
    )
    .bind(pro.0)
    .bind(now - 10)
    .bind(now + 10)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        membership::effective_tier(&pool, pro, now).await.unwrap(),
        Tier::Starter
    );
}

#[tokio::test]
async fn membership_switch_keeps_old_free_quota_until_turned_on() {
    let Ctx { _dir, pool } = setup().await;
    let tenant =
        timerbox_cloud::models::TenantId(insert_tenant(&pool, "free@example.com", "free").await);
    let now = 1_800_000_000_i64;

    // 开关未设置：Free 沿用旧额度（存量用户不受收紧影响）
    assert!(!membership::enabled(&pool).await.unwrap());
    assert_eq!(
        membership::effective_limits_in(&mut pool.acquire().await.unwrap(), tenant, now)
            .await
            .unwrap()
            .tasks,
        10
    );
    assert_eq!(
        membership::effective_limits_in(&mut pool.acquire().await.unwrap(), tenant, now)
            .await
            .unwrap()
            .credentials,
        5
    );

    // 打开开关：Free 按新方案 1 任务 / 3 账号 / 30 次，日志保留 7 天
    settings::set(&pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let lim = membership::effective_limits_in(&mut pool.acquire().await.unwrap(), tenant, now)
        .await
        .unwrap();
    assert_eq!(lim.tasks, 1);
    assert_eq!(lim.credentials, 3);
    assert_eq!(lim.cloud_runs, 30);
    assert_eq!(lim.log_retention_days, 7);
    assert!(!lim.webhook);

    // 付费档不受开关影响：Plus 仍是 15/20/200
    let plus =
        timerbox_cloud::models::TenantId(insert_tenant(&pool, "plus@example.com", "plus").await);
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,status,source,source_ref,starts_at,ends_at,created_at) \
         VALUES (?, 'plus','active','grant','plus',1,2000000000,1)",
    )
    .bind(plus.0).execute(&pool).await.unwrap();
    settings::set(&pool, membership::ENABLED, "0")
        .await
        .unwrap();
    let lim = membership::effective_limits_in(&mut pool.acquire().await.unwrap(), plus, now)
        .await
        .unwrap();
    assert_eq!((lim.tasks, lim.credentials, lim.cloud_runs), (15, 20, 200));
}

#[tokio::test]
async fn new_invited_user_gets_free_plan_not_legacy_invite() {
    let Ctx { _dir, pool } = setup().await;
    let admin = auth::create_tenant(&pool, "adm@example.com", "password-123", true)
        .await
        .unwrap();
    let code = auth::create_invite(&pool, admin, 7).await.unwrap();
    let invited = auth::join_with_invite(&pool, &code, "new@example.com", "password-123")
        .await
        .unwrap();
    let plan: String = sqlx::query_scalar("SELECT plan FROM tenants WHERE id = ?")
        .bind(invited.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(plan, "free", "新加入的用户应进入 Free 档，而不是历史最宽档");
}
