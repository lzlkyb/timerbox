use super::*;

fn interest() -> Vec<String> {
    // 顺序与适配器里一致：签到接口排在状态接口前面
    vec![
        "/api/checkin".into(),
        "/api/checkin/status".into(),
        "/api/user/self".into(),
    ]
}

#[test]
fn status_query_is_not_mistaken_for_the_checkin_receipt() {
    // 状态查询的路径以签到接口为前缀：必须认成状态查询，哪怕它排在后面
    assert_eq!(
        api_of(&interest(), "/api/checkin/status"),
        Some("/api/checkin/status")
    );
    assert_eq!(api_of(&interest(), "/api/checkin"), Some("/api/checkin"));
}

#[test]
fn prefix_must_end_on_a_path_boundary() {
    // `/api/checkin/summary` 不是 `/api/checkin`，`/api/checkins` 也不是
    assert_eq!(api_of(&interest(), "/api/checkins"), None);
}

#[test]
fn unrelated_paths_match_nothing() {
    assert_eq!(api_of(&interest(), "/"), None);
    assert_eq!(api_of(&interest(), "/api/user"), None);
}

fn hit(api: &str, method: &str, failed: bool) -> ApiHit {
    ApiHit {
        session: "s".into(),
        request_id: "r".into(),
        api: api.into(),
        method: method.into(),
        status: 200,
        retry_after: None,
        failed,
    }
}

/// 签到状态查询与签到动作共用一个路径时必须按方法分开：
/// 签到前那次 GET 的成功响应不能当成「这次签到了」。
#[test]
fn receipt_must_come_from_a_post() {
    let hits = vec![hit("/api/user/checkin", "GET", false)];
    assert!(last_hit(&hits, "/api/user/checkin", None).is_some());
    assert!(last_hit(&hits, "/api/user/checkin", Some("POST")).is_none());

    let hits = vec![
        hit("/api/user/checkin", "GET", false),
        hit("/api/user/checkin", "POST", false),
    ];
    assert_eq!(
        last_hit(&hits, "/api/user/checkin", Some("POST")).map(|h| h.method.as_str()),
        Some("POST")
    );
}

/// 失败也只认对应方法的：状态查询失败不该被当成「签到请求失败」。
#[test]
fn failed_receipt_also_respects_the_method() {
    let hits = vec![hit("/api/user/checkin", "GET", true)];
    assert!(failed_hits(&hits, "/api/user/checkin", None));
    assert!(!failed_hits(&hits, "/api/user/checkin", Some("POST")));
}

/// new-api 的会话接口要求 `New-API-User` 头（站点前端 axios 默认头）。
/// 页面内请求必须带上 `localStorage.user.id`，否则已登录会被 401 误判成未登录。
#[test]
fn page_fetch_carries_the_new_api_user_header() {
    let script = js_fetch("GET", "/api/user/self");
    assert!(
        script.contains("New-API-User"),
        "脚本必须带 New-API-User 头: {script}"
    );
    assert!(
        script.contains("localStorage.getItem('user')"),
        "uid 取站点存的 user 对象"
    );
    assert!(script.contains("headers"), "头要传进 fetch 的 init");
}

/// 站点限流的 `Retry-After` 只认秒数；日期写法或坏值当作没给。
#[test]
fn retry_after_reads_seconds_only() {
    let secs = |v: Value| retry_after_secs(&serde_json::json!({ "Retry-After": v }));
    assert_eq!(secs(serde_json::json!("120")), Some(120));
    assert_eq!(secs(serde_json::json!(" 30 ")), Some(30));
    assert_eq!(
        secs(serde_json::json!("Wed, 21 Oct 2015 07:28:00 GMT")),
        None
    );
    assert_eq!(secs(serde_json::json!("soon")), None);
    assert_eq!(retry_after_secs(&serde_json::json!({})), None);
    // 头名大小写不敏感
    assert_eq!(
        retry_after_secs(&serde_json::json!({ "retry-after": "5" })),
        Some(5)
    );
}
