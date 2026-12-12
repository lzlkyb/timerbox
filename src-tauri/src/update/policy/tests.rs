use super::*;

fn policy(min: &str, latest: &str, enforced: bool) -> UpdatePolicy {
    UpdatePolicy {
        schema: SUPPORTED_SCHEMA,
        latest_version: latest.into(),
        min_supported_version: min.into(),
        enforced,
        grace_until: None,
        message: None,
        updated_at: Some("2026-01-01T00:00:00Z".into()),
        expires_at: Some("2099-01-01T00:00:00Z".into()),
    }
}

#[test]
fn old_client_is_required_to_update() {
    let v = judge(&policy("0.3.0", "0.3.0", true), "0.2.0");
    assert!(matches!(v, Verdict::Required { .. }));
}

#[test]
fn up_to_date_client_is_not_blocked() {
    let v = judge(&policy("0.3.0", "0.3.0", true), "0.3.0");
    assert_eq!(v, Verdict::NotRequired);
    assert_eq!(
        judge(&policy("0.3.0", "0.3.0", true), "0.4.0"),
        Verdict::NotRequired
    );
}

#[test]
fn disabled_policy_never_blocks() {
    assert_eq!(
        judge(&policy("9.9.9", "9.9.9", false), "0.1.0"),
        Verdict::NotRequired
    );
}

#[test]
fn contradictory_policy_fails_open() {
    assert_eq!(
        judge(&policy("0.5.0", "0.3.0", true), "0.1.0"),
        Verdict::NotRequired
    );
}

#[test]
fn unknown_schema_fails_open() {
    let mut p = policy("9.9.9", "9.9.9", true);
    p.schema = 99;
    assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);
}

#[test]
fn grace_period_defers_blocking() {
    let mut p = policy("9.9.9", "9.9.9", true);
    p.grace_until = Some("2099-01-01T00:00:00Z".into());
    assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);

    p.grace_until = Some("2026-02-01T00:00:00Z".into());
    assert!(matches!(judge(&p, "0.1.0"), Verdict::Required { .. }));
}

#[test]
fn expired_policy_self_heals() {
    let mut p = policy("9.9.9", "9.9.9", true);
    p.expires_at = Some("2026-02-01T00:00:00Z".into());
    assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);
}

#[test]
fn future_policy_is_rejected() {
    let mut p = policy("9.9.9", "9.9.9", true);
    p.updated_at = Some("2099-01-01T00:00:00Z".into());
    assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);
}

#[test]
fn malformed_dates_do_not_block() {
    // 时间格式错 → 整份策略作废（fail-open），不能因为一个字符串把用户挡住
    let mut p = policy("9.9.9", "9.9.9", true);
    p.grace_until = Some("不是时间".into());
    p.expires_at = Some("也不是".into());
    assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);
}

#[test]
fn policy_url_is_sibling_of_manifest() {
    assert_eq!(
        policy_url_from_manifest("http://127.0.0.1:8899/updater.json").as_deref(),
        Some("http://127.0.0.1:8899/update-policy.json")
    );
    assert_eq!(
        policy_url_from_manifest("https://example.com/a/b/updater.json").as_deref(),
        Some("https://example.com/a/b/update-policy.json")
    );
    assert_eq!(policy_url_from_manifest("not-a-url"), None);
}

#[test]
fn newer_policy_wins_even_from_lower_priority_source() {
    let old = policy("0.1.0", "0.2.0", true);
    let mut new = policy("0.1.0", "0.3.0", true);
    new.updated_at = Some("2026-02-01T00:00:00Z".into());
    assert!(prefer_policy(&new, &old));
    assert!(!prefer_policy(&old, &new));
}

/// 发版 CI 必须有夹具；用真正写进客户端的公钥验签，不能换成测试公钥自证。
#[test]
fn generated_policy_fixture_verifies_when_present() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let file = root.join("dist/update-policy.json");
    if !file.exists() && std::env::var_os("TIMERBOX_REQUIRE_POLICY_FIXTURE").is_none() {
        return;
    }
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    let key = conf["plugins"]["updater"]["pubkey"].as_str().unwrap();
    let body = std::fs::read(&file).expect("发布策略必须存在");
    let signature =
        std::fs::read_to_string(file.with_extension("json.sig")).expect("策略签名必须存在");
    verify_with_pubkey(key, &body, signature.trim()).expect("策略必须通过客户端公钥验签");
    let mut tampered = body.clone();
    tampered.push(b' ');
    assert!(
        verify_with_pubkey(key, &tampered, signature.trim()).is_err(),
        "正文改一个字节必须拒绝"
    );
    assert!(
        verify_with_pubkey(key, &body, "").is_err(),
        "空签名必须拒绝"
    );
}

#[test]
fn cache_ttl_rejects_future_and_stale() {
    let now = parse_rfc3339("2026-01-10T00:00:00Z").unwrap();
    assert!(cache_is_fresh("2026-01-09T00:00:00Z", now));
    assert!(!cache_is_fresh("2025-12-01T00:00:00Z", now));
    assert!(!cache_is_fresh("2026-02-01T00:00:00Z", now));
    assert!(!cache_is_fresh("不是时间", now));
}

/// 最低版本必须真的发得出来：策略先于发版生效、或新版本被撤回时，
/// 照着策略锁界面只会把用户锁在一个装不到的版本上。
#[test]
fn requirement_must_actually_be_published() {
    // 清单里的最新版达到或超过最低要求：可以强制
    assert!(requirement_reachable("0.3.0", Some("0.3.0")));
    assert!(requirement_reachable("0.3.0", Some("0.4.1")));
    assert!(
        requirement_reachable("0.3.0", Some("v0.3.0")),
        "清单可能带 v 前缀"
    );
    // 清单里的最新版还低于最低要求（策略发早了 / 新版被撤回）：不能强制
    assert!(!requirement_reachable("0.3.0", Some("0.2.9")));
    // 清单说「已是最新」，但当前版本低于最低要求：同样装不到，不能强制
    assert!(!requirement_reachable("0.3.0", None));
    // 版本号按数字比，不能按字符串比
    assert!(!requirement_reachable("0.10.0", Some("0.9.9")));
    assert!(requirement_reachable("0.9.9", Some("0.10.0")));
}
