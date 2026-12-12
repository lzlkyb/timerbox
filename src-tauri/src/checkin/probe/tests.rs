use super::*;

fn status(over: Vec<(&str, Value)>) -> Value {
    let mut data = serde_json::json!({
        "version": "v0.9.5",
        "system_name": "Relay",
        "github_oauth": false,
        "linuxdo_oauth": false,
        "quota_per_unit": 500_000,
    });
    for (k, v) in over {
        data[k] = v;
    }
    serde_json::json!({ "success": true, "message": "", "data": data })
}

/// 地址怎么写都能认：带路径、带查询串、没写协议，最后都落到同一个入口。
#[test]
fn an_address_becomes_a_bare_origin() {
    for raw in [
        "https://relay.example",
        "https://relay.example/login?x=1",
        "  relay.example/console  ",
        "https://RELAY.example/",
    ] {
        assert_eq!(
            normalize_origin(raw, true).unwrap(),
            "https://relay.example",
            "{raw}"
        );
    }
}

/// 用户填的是外部输入：不能借它让应用去连本机、内网或明文 http 的服务。
#[test]
fn only_public_https_origins_are_probed() {
    for (raw, why) in [
        ("http://relay.example", "明文 http"),
        ("https://127.0.0.1", "回环地址"),
        ("https://192.168.1.4", "内网地址"),
        ("https://localhost", "localhost"),
        ("https://relay.example:8443", "带端口"),
        ("https://user:pw@relay.example", "带用户信息段"),
        ("https://intranet", "没有点的域名"),
        ("ftp://relay.example", "不是 http"),
        ("not a url", "不是网址"),
    ] {
        assert!(
            normalize_origin(raw, true).is_err(),
            "{why} 应被拒绝: {raw}"
        );
    }
    // 端到端测试探测回环上的模拟站点时放宽这一条
    assert_eq!(
        normalize_origin("http://127.0.0.1:8899", false).unwrap(),
        "http://127.0.0.1:8899"
    );
}

/// 认不出就不猜：不是 New API 一族形状的响应不当成站点。
#[test]
fn a_status_body_that_is_not_new_api_is_not_recognized() {
    assert!(read_status(&serde_json::json!({ "success": true })).is_none());
    assert!(read_status(&serde_json::json!({ "success": true, "data": [] })).is_none());
    assert!(read_status(&Value::Null).is_none());
    let facts = read_status(&status(vec![
        ("github_oauth", true.into()),
        ("linuxdo_oauth", true.into()),
        ("checkin_enabled", true.into()),
        ("turnstile_check", true.into()),
    ]))
    .expect("New API 的形状");
    assert_eq!(facts.label, "Relay");
    assert_eq!(facts.version.as_deref(), Some("v0.9.5"));
    assert_eq!(facts.oauth, ["github", "linuxdo"]);
    assert_eq!(facts.checkin_enabled, Some(true));
    assert!(facts.turnstile);
    assert_eq!(facts.quota_per_unit, Some(500_000));
}

/// 独立签到看接口在不在：在（要求登录）就是有；404 且没开就是「登录即签到」。
#[test]
fn checkin_kind_follows_the_route_then_the_flag() {
    let ask_login = (401, serde_json::json!({"success": false}));
    // 签到接口要登录、账号接口不要 → 这条路确实存在
    assert_eq!(
        classify_checkin(None, Some(&ask_login), false),
        CheckinKind::Independent
    );
    // 实测：AgentRouter 对 /api/user/checkin 和 /api/user/self 都回 401，
    // 是全局守卫在答话，不是「签到接口存在」。这种时候只能信字段。
    assert_eq!(
        classify_checkin(None, Some(&ask_login), true),
        CheckinKind::OnLogin
    );
    assert_eq!(
        classify_checkin(Some(true), Some(&ask_login), true),
        CheckinKind::Independent
    );

    let forbidden = (403, Value::Null);
    assert_eq!(
        classify_checkin(None, Some(&forbidden), false),
        CheckinKind::Independent
    );

    let missing = (404, Value::Null);
    // 没有这个接口：旧分支靠「登录即签到」，由字段或默认来定
    assert_eq!(
        classify_checkin(None, Some(&missing), false),
        CheckinKind::OnLogin
    );
    assert_eq!(
        classify_checkin(Some(false), Some(&missing), false),
        CheckinKind::OnLogin
    );
    // 问不出来（超时）时只信字段
    assert_eq!(
        classify_checkin(Some(true), None, false),
        CheckinKind::Independent
    );
    assert_eq!(
        classify_checkin(Some(true), Some(&missing), false),
        CheckinKind::Independent
    );

    // 接口在但站点说没开
    let refused = (
        200,
        serde_json::json!({"success": false, "message": "未开启签到"}),
    );
    assert_eq!(
        classify_checkin(None, Some(&refused), false),
        CheckinKind::None
    );
}

/// 用户站点的 id 跟着主机名走：同一个站点重复添加就是更新。
#[test]
fn a_custom_site_is_named_after_its_host() {
    assert!(template::provider_ids().contains(&"github"));
    assert!(format!("{CUSTOM_PREFIX}{}", "relay.example").starts_with("custom:"));
}
