use super::*;

fn input(kind: &str, payload: Value) -> CredentialInput {
    CredentialInput {
        kind: kind.into(),
        subject: "conn-1".into(),
        label: "主账号".into(),
        origin: "https://api.example.com/console?x=1#y".into(),
        payload,
    }
}

#[test]
fn origin_is_normalized() {
    let (origin, _) = validate(&input(
        KIND_NEWAPI,
        serde_json::json!({"token": "t", "user_id": 7}),
    ))
    .unwrap();
    assert_eq!(origin, "https://api.example.com");
}

#[test]
fn newapi_needs_token_or_cookie_and_user_id() {
    assert!(validate(&input(KIND_NEWAPI, serde_json::json!({"user_id": 7}))).is_err());
    assert!(validate(&input(KIND_NEWAPI, serde_json::json!({"token": "t"}))).is_err());
    assert!(
        validate(&input(
            KIND_NEWAPI,
            serde_json::json!({"cookie": "session=x", "user_id": 7})
        ))
        .is_ok()
    );
}

#[test]
fn zepp_needs_a_password() {
    assert!(validate(&input(KIND_ZEPP, serde_json::json!({"username": "a"}))).is_err());
    assert!(
        validate(&input(
            KIND_ZEPP,
            serde_json::json!({"username": "a", "password": "p"})
        ))
        .is_ok()
    );
}

#[test]
fn tasks_map_to_the_credential_they_need() {
    assert_eq!(
        key_for("site-checkin", Some("conn-1"), "task-1", None),
        (KIND_NEWAPI.to_string(), "conn-1".to_string())
    );
    assert_eq!(
        key_for("site-checkin", None, "task-1", None),
        (KIND_NEWAPI.to_string(), "task-1".to_string())
    );
    assert_eq!(
        key_for("zepp-step", Some("conn-9"), "task-1", None),
        (KIND_ZEPP.to_string(), ZEPP_SUBJECT.to_string())
    );
    assert_eq!(
        key_for("zepp-step", None, "task-1", Some("  ")),
        (KIND_ZEPP.to_string(), ZEPP_SUBJECT.to_string())
    );
    assert_eq!(
        key_for("zepp-step", None, "task-1", Some("acc-42")),
        (KIND_ZEPP.to_string(), "acc-42".to_string())
    );
}

#[test]
fn unknown_kind_and_bad_url_are_rejected() {
    assert!(validate(&input("other", serde_json::json!({}))).is_err());
    let mut bad = input(KIND_ZEPP, serde_json::json!({"password": "p"}));
    bad.origin = "ftp://x".into();
    assert!(validate(&bad).is_err());
}

/// 账号密码登录写入的新格式必须能上传，否则「本机绑定成功、切云端就失败」。
/// 这个形状是 `LoginAuth` 序列化出来的，字段不止一个，不能按老格式的字段个数卡。
#[test]
fn agentrouter_login_payload_is_accepted() {
    let credential = daily::Site::Agentrouter.credential();
    let origin = daily::Site::Agentrouter.origin();
    for (strategy, token, secret) in [
        ("token", "long-lived-token", ""),
        ("password", "", "site-password"),
    ] {
        let mut payload = serde_json::json!({
            "strategy": strategy,
            "login": "me@example.org",
            "user_id": 42,
        });
        if !token.is_empty() {
            payload["token"] = token.into();
        }
        if !secret.is_empty() {
            payload["secret"] = secret.into();
        }
        let mut next = input(credential, payload);
        next.origin = origin.into();
        validate(&next).unwrap_or_else(|e| panic!("{strategy} 策略应当被接受: {e}"));
    }
}

/// 新格式但内容不完整时要拒绝：只有 strategy 没有 uid / 登录名，执行时必然失败。
#[test]
fn incomplete_login_payload_is_rejected() {
    let mut next = input(
        daily::Site::Agentrouter.credential(),
        serde_json::json!({"strategy": "token", "login": "me@example.org", "user_id": 0}),
    );
    next.origin = daily::Site::Agentrouter.origin().into();
    assert!(validate(&next).is_err());
}

/// 老格式（`uid:令牌` 挤在一个字段里）仍然要能上传，别让升级把存量账号打断。
#[test]
fn legacy_agentrouter_payload_still_accepted() {
    let mut next = input(
        daily::Site::Agentrouter.credential(),
        serde_json::json!({"token": "42:abcdef"}),
    );
    next.origin = daily::Site::Agentrouter.origin().into();
    validate(&next).expect("老格式应当继续可用");
}
