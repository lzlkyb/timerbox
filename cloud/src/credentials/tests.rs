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
        key_for("site-checkin", Some("conn-1"), "task-1"),
        (KIND_NEWAPI.to_string(), "conn-1".to_string())
    );
    assert_eq!(
        key_for("site-checkin", None, "task-1"),
        (KIND_NEWAPI.to_string(), "task-1".to_string())
    );
    assert_eq!(
        key_for("zepp-step", Some("conn-9"), "task-1"),
        (KIND_ZEPP.to_string(), ZEPP_SUBJECT.to_string())
    );
}

#[test]
fn unknown_kind_and_bad_url_are_rejected() {
    assert!(validate(&input("other", serde_json::json!({}))).is_err());
    let mut bad = input(KIND_ZEPP, serde_json::json!({"password": "p"}));
    bad.origin = "ftp://x".into();
    assert!(validate(&bad).is_err());
}
