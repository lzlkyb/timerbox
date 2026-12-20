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

/// 守卫：WorkBuddy 登录写入的 uid 是 UUID，凭据校验必须放行。
///
/// 这里曾在 `is_ascii_digit()` 上多卡一道，于是登录明明成功、账号却一个也存不进来
/// （报「没有可用的用户 ID」）。这个测试同时锁住「UUID 通过」和「残缺格式拒绝」。
#[test]
fn workbuddy_uid_may_be_a_uuid() {
    let kind = daily::Site::Workbuddy.credential();
    let origin = daily::Site::Workbuddy.origin();
    let payload = |uid: &str, domain: &str| {
        serde_json::json!({
            "token": "access-token",
            "refresh_token": "refresh-token",
            "uid": uid,
            "domain": domain,
        })
    };
    for uid in ["2d708ec3-d2a7-4c37-8d8f-02b44bd868c1", "330100630898"] {
        let mut next = input(kind, payload(uid, "www.workbuddy.cn"));
        next.origin = origin.into();
        validate(&next).unwrap_or_else(|e| panic!("uid={uid} 应当被接受: {e}"));
    }
    // 缺 domain、uid 带空白/非法字符都要拒
    for (uid, domain) in [
        ("2d708ec3-d2a7-4c37-8d8f-02b44bd868c1", ""),
        ("bad uid", "www.workbuddy.cn"),
        ("", "www.workbuddy.cn"),
    ] {
        let mut next = input(kind, payload(uid, domain));
        next.origin = origin.into();
        assert!(
            validate(&next).is_err(),
            "uid={uid:?} domain={domain:?} 应当被拒绝"
        );
    }
}

/// 守卫：星驰是 sub2api，凭据必须是「双令牌」，只认 `{token}` 会把它挡在门外。
///
/// 星驰没有 New API 那种长期访问令牌，只有短期 access_token + 滚动 refresh_token。
/// 如果校验只接受单字段 `{token}`，用户把续期令牌填对了也会被报「格式无效」，
/// 「存不进去」和「签到失败」会看起来像两个无关的故障。
#[test]
fn xingchi_accepts_rotating_refresh_token() {
    let kind = daily::Site::Xingchi.credential();
    let origin = daily::Site::Xingchi.origin();
    let check = |payload: serde_json::Value| {
        let mut next = input(kind, payload);
        next.origin = origin.into();
        validate(&next)
    };
    // 新格式：access_token + refresh_token（access 可以暂时为空，等第一次续期填上）
    check(serde_json::json!({
        "token": "access-token",
        "refresh_token": "refresh-token",
        "expires_at": 1_800_000_000_i64,
        "login": "me@example.org",
    }))
    .expect("双令牌凭据必须被接受");
    check(serde_json::json!({
        "token": "",
        "refresh_token": "refresh-token",
        "expires_at": 0,
    }))
    .expect("只有续期令牌也应被接受：第一次执行前续期就会把 access 填上");
    // 老格式：单个手填访问令牌，继续放行（过期后走「重新授权」提示）
    check(serde_json::json!({"token": "hand-filled-token"})).expect("老格式必须继续可用");
    // 空的续期令牌不算「有续期能力」，不能放进来
    check(serde_json::json!({"token": "a", "refresh_token": ""}))
        .expect_err("空的 refresh_token 不该被当成双令牌");
    check(serde_json::json!({"token": "a", "refresh_token": "refresh with space"}))
        .expect_err("续期令牌含空白必须拒绝");
}

/// 守卫：MiniMax Code 走 OAuth 设备授权，凭据必须是双令牌。
///
/// 没有 refresh_token 的裸 access 过期后无法自动续期；access 可以暂时为空
/// （刚签发或刚轮换），续期时填上。
#[test]
fn minimax_requires_refresh_token() {
    let kind = daily::Site::Minimax.credential();
    let origin = daily::Site::Minimax.origin();
    let check = |payload: serde_json::Value| {
        let mut next = input(kind, payload);
        next.origin = origin.into();
        validate(&next)
    };
    check(serde_json::json!({
        "token": "access-token",
        "refresh_token": "refresh-token",
        "expires_at": 1_800_000_000_i64,
        "login": "me@example.org",
    }))
    .expect("MiniMax 双令牌凭据必须被接受");
    check(serde_json::json!({
        "token": "",
        "refresh_token": "refresh-token",
        "expires_at": 0,
    }))
    .expect("只有续期令牌也应被接受");
    check(serde_json::json!({"token": "hand-filled-token"})).expect_err("只有裸令牌不能通过");
    check(serde_json::json!({"token": "a", "refresh_token": ""}))
        .expect_err("空的 refresh_token 必须拒绝");
    check(serde_json::json!({"token": "a", "refresh_token": "rt", "login": "x".repeat(200)}))
        .expect_err("过长的 login 必须拒绝");
}

/// 守卫：魔搭接受裸 `ms-` 令牌，也要接受用户粘贴的整段 Cookie（桌面端绑定入口
/// 明说了可以贴 Cookie）。只认裸令牌会让 Cookie 串在云端校验这一步被拒，
/// 表现为「本机绑定成功、切云端时却报授权格式无效」。
#[test]
fn modelscope_accepts_bare_token_and_pasted_cookie() {
    let kind = daily::Site::Modelscope.credential();
    let origin = daily::Site::Modelscope.origin();
    let check = |payload: serde_json::Value| {
        let mut next = input(kind, payload);
        next.origin = origin.into();
        validate(&next)
    };
    check(serde_json::json!({"token": "ms-abc123"})).expect("裸 ms- 令牌必须通过");
    check(serde_json::json!({
        "token": "Cookie: m_session_id=ms-abc123; csrf_token=secret",
    }))
    .expect("粘贴整段 Cookie 必须通过");
    check(serde_json::json!({"token": "m_session_id=\"ms-abc123\""}))
        .expect("带引号的 m_session_id 必须通过");
    // 认不出 m_session_id 的 Cookie 串（空格/分号残留）与多余字段都必须拒绝
    check(serde_json::json!({"token": "csrf_token=only"}))
        .expect_err("无 m_session_id 的串必须拒绝");
    check(serde_json::json!({"token": "ms-abc 123"})).expect_err("含空白必须拒绝");
    check(serde_json::json!({"token": ""})).expect_err("空令牌必须拒绝");
    check(serde_json::json!({"token": "ms-abc123", "uid": "x"})).expect_err("多余字段必须拒绝");
}
