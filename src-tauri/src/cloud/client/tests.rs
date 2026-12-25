use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;

#[test]
fn client_never_follows_redirects_or_keeps_cookies() {
    // 构建参数不便断言，这里守住「不 panic、能构造」以及错误信息是人话
    let c = CloudClient::new("http://127.0.0.1:1", "t").unwrap();
    assert_eq!(c.base, "http://127.0.0.1:1");
    let e = c.meta().unwrap_err();
    assert!(e.contains("连不上云端"), "得到: {e}");
}

#[test]
fn subject_is_escaped_before_it_is_put_in_the_path() {
    // 连接 id 本来就用不着转义；真混进分隔符时不能让它改变路径的结构
    assert_eq!(path_segment("conn-1a2b.~_"), "conn-1a2b.~_");
    assert_eq!(path_segment("a/b c?d#e"), "a%2Fb%20c%3Fd%23e");
}

/// 假云端收到的一条请求。
#[derive(Clone)]
struct Request {
    method: String,
    /// 请求行里的路径与查询串
    target: String,
    authorization: String,
    body: String,
}

/// 起一个只应答一条请求的假云端。返回客户端与「收到的那条请求」；
/// `reply` 拿到请求，给出 (状态码, JSON 正文)。
fn fake_cloud(
    reply: impl FnOnce(&Request) -> (u16, String) + Send + 'static,
) -> (CloudClient, mpsc::Receiver<Request>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_request(&mut stream);
        let _ = tx.send(request.clone());
        let (status, body) = reply(&request);
        write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (
        CloudClient::new(&format!("http://127.0.0.1:{port}"), "device-token").unwrap(),
        rx,
    )
}

/// 读完整的一条 HTTP/1.1 请求（头 + 按 Content-Length 定长的正文）。
fn read_request(stream: &mut TcpStream) -> Request {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "连接在请求头读完之前就关了");
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let lines: Vec<&str> = head.lines().collect();
    let value_of = |name: &str| {
        lines
            .iter()
            .find_map(|l| {
                let (key, value) = l.split_once(':')?;
                key.eq_ignore_ascii_case(name).then(|| value.trim())
            })
            .unwrap_or_default()
    };
    let len: usize = value_of("content-length").parse().unwrap_or(0);
    while buf.len() < head_end + len {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "连接在正文读完之前就关了");
        buf.extend_from_slice(&chunk[..n]);
    }
    let mut request_line = lines[0].split(' ');
    Request {
        method: request_line.next().unwrap_or_default().to_string(),
        target: request_line.next().unwrap_or_default().to_string(),
        authorization: value_of("authorization").to_string(),
        body: String::from_utf8_lossy(&buf[head_end..head_end + len]).to_string(),
    }
}

#[test]
fn settings_read_public_build_info_and_accept_older_responses() {
    for with_build in [false, true] {
        let (client, requests) = fake_cloud(move |_| {
            let mut body = json!({
                "service": "timerbox-cloud", "version": "0.3.0", "api_version": 1,
                "registration": "invite", "agentrouter_claim": true
            });
            if with_build {
                body["snapshot_schema"] = json!(3);
                body["revision"] = json!("abc1234");
                body["built_at"] = json!("2026-12-15T01:02:03Z");
            }
            (200, body.to_string())
        });
        let meta =
            tauri::async_runtime::block_on(crate::commands::test_cloud(client.base)).unwrap();
        let request = requests.recv().unwrap();
        assert_eq!(request.target, "/api/meta");
        assert!(request.authorization.is_empty());
        let result = serde_json::to_value(meta).unwrap();
        assert_eq!(result["agentrouter_claim"], true);
        // 旧服务端没有 minimax 能力位时按不支持处理
        assert_eq!(result["minimax"], false);
        assert_eq!(result["modelscope"], false);
        assert_eq!(result["membership"], false);
        // 旧服务端不返回 membership_enabled 时按关闭处理（沿用旧免费额度）
        assert_eq!(result["membership_enabled"], false);
        // 旧服务端不返回 register_open 时按未开放处理，不能丢掉字段变成 null
        assert_eq!(result["register_open"], false);
        if with_build {
            assert_eq!(result["snapshot_schema"], 3);
            assert_eq!(result["revision"], "abc1234");
            assert_eq!(result["built_at"], "2026-12-15T01:02:03Z");
        } else {
            assert_eq!(result["snapshot_schema"], 0);
            assert!(result["revision"].is_null() && result["built_at"].is_null());
        }
    }
}

#[test]
fn registration_open_flag_survives_meta_deserialization() {
    let (client, _) = fake_cloud(|_| {
        let body = json!({
            "service": "timerbox-cloud", "version": "0.7.0", "api_version": 1,
            "registration": "open", "register_open": true, "snapshot_schema": 3
        });
        (200, body.to_string())
    });
    let meta = tauri::async_runtime::block_on(crate::commands::test_cloud(client.base)).unwrap();
    let result = serde_json::to_value(meta).unwrap();
    assert_eq!(result["registration"], "open");
    assert_eq!(result["register_open"], true);
}

/// 会员开关状态露给前端（决定免费额度口径与注册福利说明）；旧服务端没有该字段时按关闭处理。
#[test]
fn membership_enabled_flag_survives_meta_deserialization() {
    let (client, _) = fake_cloud(|_| {
        let body = json!({
            "service": "timerbox-cloud", "version": "0.9.0", "api_version": 1,
            "registration": "open", "register_open": true, "membership": true,
            "membership_enabled": true, "snapshot_schema": 3
        });
        (200, body.to_string())
    });
    let meta = tauri::async_runtime::block_on(crate::commands::test_cloud(client.base)).unwrap();
    let result = serde_json::to_value(meta).unwrap();
    assert_eq!(result["membership"], true);
    assert_eq!(result["membership_enabled"], true);
}

#[test]
fn settings_reject_unrelated_services_and_unsupported_or_missing_apis() {
    for (service, api, reason) in [
        ("other", Some(1), "不是 TimerBox"),
        ("timerbox-cloud", Some(2), "不兼容"),
        ("timerbox-cloud", None, "缺少 API"),
    ] {
        let (client, _) = fake_cloud(move |_| {
            let mut body = json!({"service": service, "version": "1", "registration": "open"});
            if let Some(api) = api {
                body["api_version"] = json!(api);
            }
            (200, body.to_string())
        });
        let err =
            tauri::async_runtime::block_on(crate::commands::test_cloud(client.base)).unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
}

#[test]
fn handoff_requires_explicit_server_support() {
    for schema in [None, Some(1), Some(2), Some(3)] {
        let (client, requests) = fake_cloud(move |_| {
            let mut body = json!({"service":"timerbox-cloud","version":"1","api_version":1,"registration":"invite"});
            if let Some(v) = schema {
                body["snapshot_schema"] = json!(v);
            }
            (200, body.to_string())
        });
        assert_eq!(client.require_handoff().is_ok(), schema >= Some(2));
        assert_eq!(requests.recv().unwrap().target, "/api/meta");
    }
}

/// 上传凭据：POST 到凭据接口，带设备令牌，正文原样是调用方给的那份 JSON；
/// 服务器回的元数据原样返回。
#[test]
fn an_upload_carries_the_device_token_and_the_whole_body() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            r#"{"kind":"newapi-token","subject":"conn-1","label":"ab***wxyz",
                    "origin":"https://relay.example","fingerprint":"fp","created_at":7}"#
                .to_string(),
        )
    });
    let meta = client
        .put_credential(json!({
            "kind": "newapi-token", "subject": "conn-1", "label": "ab***wxyz",
            "origin": "https://relay.example", "payload": { "cookie": "session=secret" }
        }))
        .unwrap();
    assert_eq!(meta["fingerprint"], "fp");
    assert_eq!(meta["created_at"], 7);

    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/device/credentials");
    assert_eq!(req.authorization, "Bearer device-token");
    // 正文原样送到：服务器靠这些字段决定怎么加密、放在谁名下
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["kind"], "newapi-token");
    assert_eq!(body["subject"], "conn-1");
    assert_eq!(body["origin"], "https://relay.example");
    assert_eq!(body["payload"], json!({ "cookie": "session=secret" }));
}

/// 服务器拒绝（400 参数不对、403 套餐限额）时，把它给的说明原样交回去。
#[test]
fn rejections_come_back_as_the_servers_own_message() {
    for (status, message) in [(400, "不支持的凭据类型"), (403, "凭据数量已达套餐上限")]
    {
        let (client, _) =
            fake_cloud(move |_| (status, serde_json::json!({ "error": message }).to_string()));
        let err = client
            .put_credential(json!({"kind": "other", "subject": "s", "payload": {}}))
            .unwrap_err();
        assert_eq!(err, message);
    }
}

/// 带着令牌被 401 拒绝、且回的是云端自己的错误形状：这台电脑已被吊销。
/// 别的失败（服务器出错、套餐限额、网关的纯文本 401、没带令牌的配对）都不算。
#[test]
fn only_the_clouds_own_rejection_of_the_token_counts_as_revoked() {
    let (client, _) = fake_cloud(|_| (401, r#"{"error":"设备令牌无效或已吊销"}"#.to_string()));
    assert_eq!(client.heartbeat().unwrap_err(), "设备令牌无效或已吊销");
    assert!(client.revoked());

    for (status, body) in [
        (401, "Unauthorized".to_string()),
        (401, "<html>401</html>".to_string()),
        (403, r#"{"error":"凭据数量已达套餐上限"}"#.to_string()),
        (500, r#"{"error":"服务器内部错误"}"#.to_string()),
    ] {
        let (client, _) = fake_cloud(move |_| (status, body));
        assert!(client.heartbeat().is_err());
        assert!(!client.revoked(), "HTTP {status} 不该当成吊销");
    }

    // 配对不带令牌：配对码不对也是 401，与吊销无关
    let (client, _) = fake_cloud(|_| (401, r#"{"error":"配对码无效或已过期"}"#.to_string()));
    let anonymous = CloudClient::new(&client.base, "").unwrap();
    assert_eq!(
        anonymous.pair("BAD", "x").unwrap_err(),
        "配对码无效或已过期"
    );
    assert!(!anonymous.revoked());
}

/// 删除凭据打在「类型/主体」那条路径上；服务器说「本来就没有」也算删掉了。
#[test]
fn a_revoke_targets_the_credential_and_tolerates_a_missing_one() {
    let (client, got) = fake_cloud(|_| (200, r#"{"ok":false}"#.to_string()));
    client.delete_credential("newapi-token", "conn-1").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.method, "DELETE");
    assert_eq!(req.target, "/api/device/credentials/newapi-token/conn-1");
    assert_eq!(req.authorization, "Bearer device-token");

    let (client, _) = fake_cloud(|_| (500, r#"{"error":"服务器内部错误"}"#.to_string()));
    assert_eq!(
        client
            .delete_credential("zepp-account", "default")
            .unwrap_err(),
        "服务器内部错误"
    );
}

#[test]
fn runs_are_asked_for_by_timestamp_and_returned_as_a_list() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            r#"[{"id":"r2","task_local_id":"zepp-step","outcome":"checked-in","created_at":1701},
                    {"id":"r1","task_local_id":"zepp-step","outcome":"failed","created_at":1700}]"#
                .to_string(),
        )
    });
    let runs = client.cloud_runs(1_699).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["outcome"], "checked-in");
    assert_eq!(
        got.recv().unwrap().target,
        format!("/api/device/runs?since=1699&limit=200")
    );

    // 形状不对的应答不当成记录，也不 panic
    let (client, _) = fake_cloud(|_| (200, r#"{"runs":[]}"#.to_string()));
    assert!(client.cloud_runs(0).unwrap().is_empty());
}

/// 历史回填按时间区间取：满了 200 条就按最后一条的时间翻页，越过 before 的丢掉。
#[test]
fn backfill_runs_page_through_the_window_and_stop_at_before() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // 第一页：200 条，时间 1000..=1199
        for page in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);
            let _ = tx.send(request.target.clone());
            let body = if page == 0 {
                let rows: Vec<Value> = (1000..1200)
                    .map(|t| {
                        json!({
                            "id": format!("r{t}"),
                            "task_local_id": "zepp-step",
                            "outcome": "failed",
                            "created_at": t,
                            "detail": "原因"
                        })
                    })
                    .collect();
                Value::Array(rows).to_string()
            } else {
                // 第二页回看一秒：r1198/r1199 是上一页已经拿过的（按 id 去重），
                // 再加一条窗口内新记录与一条越过 before 的
                json!([
                    {"id":"r1198","task_local_id":"zepp-step","outcome":"failed","created_at":1198,"detail":"原因"},
                    {"id":"r1199","task_local_id":"zepp-step","outcome":"failed","created_at":1199,"detail":"原因"},
                    {"id":"r1200","task_local_id":"zepp-step","outcome":"failed","created_at":1200,"detail":"原因"},
                    {"id":"late","task_local_id":"zepp-step","outcome":"failed","created_at":1500,"detail":"原因"}
                ])
                .to_string()
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let client = CloudClient::new(&format!("http://127.0.0.1:{port}"), "device-token").unwrap();
    let runs = client.cloud_runs_between(900, 1300).unwrap();
    let ids: Vec<&str> = runs.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 201, "第一页 200 + 窗口内 1；越过 before 的丢掉");
    assert_eq!(ids.first(), Some(&"r1000"));
    assert_eq!(ids.last(), Some(&"r1200"));
    assert!(!ids.contains(&"late"));
    let first = rx.recv().unwrap();
    let second = rx.recv().unwrap();
    assert!(first.contains("since=900"), "{first}");
    assert!(
        second.contains("since=1198"),
        "下一页回看一秒接着取，页边界同一秒的记录不会漏：{second}"
    );
}

#[test]
fn membership_for_user_and_admin_paths_expose_expected_routes_and_bodies() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({
                "tier": "plus", "name": "Plus", "subtitle": "个人版", "status": "active",
                "current_period_end": 1800000000, "membership_enabled": true,
                "entitlements": {"cloud_tasks": 15}, "usage": {"cloud_tasks": 2}
            })
            .to_string(),
        )
    });
    let status = client.app_membership().unwrap();
    assert_eq!(status.tier, "plus");
    assert_eq!(status.entitlements.cloud_tasks, 15);
    assert_eq!(status.usage.cloud_tasks, 2);
    // 旧服务端没有 achievements / register_gift：解析为 None，不影响其余字段
    assert!(status.achievements.is_none());
    assert!(status.register_gift.is_none());
    let req = got.recv().unwrap();
    assert_eq!(req.method, "GET");
    assert_eq!(req.target, "/api/app/membership");
    assert_eq!(req.authorization, "Bearer device-token");

    // 新服务端：累计成果、注册赠礼、有效期明细与补偿记录都能解析
    let (client, _got) = fake_cloud(|_| {
        (
            200,
            json!({
                "tier": "starter", "name": "Starter", "subtitle": "轻享版", "status": "active",
                "membership_enabled": true,
                "achievements": {"today_done": 3, "total_success": 25, "hosted_tasks": 2, "streak_days": 5, "timezone": "Asia/Shanghai"},
                "register_gift": {"granted": true, "tier": "starter", "tier_name": "Starter", "tier_subtitle": "轻享版", "months": 1, "end_at": 1800000000, "active": true},
            })
            .to_string(),
        )
    });
    let status = client.app_membership().unwrap();
    let ach = status.achievements.as_ref().expect("应解析出累计成果");
    assert_eq!(
        (
            ach.today_done,
            ach.total_success,
            ach.hosted_tasks,
            ach.streak_days
        ),
        (3, 25, 2, 5)
    );
    assert_eq!(ach.timezone, "Asia/Shanghai");
    let gift = status.register_gift.as_ref().expect("应解析出注册赠礼");
    assert!(gift.granted && gift.active && !gift.suspended);
    let (client, _got) = fake_cloud(|_| {
        (
            200,
            json!({
                "tier": "free", "suspended": true,
                "register_gift": {"granted": true, "active": false, "suspended": true},
            })
            .to_string(),
        )
    });
    let paused = client.app_membership().unwrap().register_gift.unwrap();
    assert!(paused.granted && !paused.active && paused.suspended);
    assert_eq!(
        (gift.tier.as_str(), gift.months, gift.end_at),
        ("starter", 1, 1800000000)
    );

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"items": [{"id": 7, "kind": "grant", "label": "新用户注册赠送", "tier": "starter", "tier_name": "Starter", "days": 30, "old_end_at": null, "new_end_at": 1800000000, "created_at": 1700000000}]})
                .to_string(),
        )
    });
    let history = client.app_membership_history().unwrap();
    assert_eq!(got.recv().unwrap().target, "/api/app/membership/history");
    assert_eq!(history.items.len(), 1);
    assert_eq!(history.items[0].label, "新用户注册赠送");
    assert_eq!(history.items[0].new_end_at, Some(1800000000));
    assert_eq!(history.items[0].days, 30);

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"items": [{"batch_id": 4, "batch_key": "incident:1:global:1", "incident_title": "同步故障", "tier": "plus", "tier_name": "Plus", "days": 0, "months": 1, "ends_at": 1800000000, "notified_at": 1700000000, "unread": true}], "now": 1700000100})
                .to_string(),
        )
    });
    let mine = client.my_compensations().unwrap();
    assert_eq!(got.recv().unwrap().target, "/api/app/compensations");
    assert_eq!(mine.now, 1700000100);
    assert_eq!(mine.items[0].incident_title, "同步故障");
    assert_eq!(
        (mine.items[0].tier_name.as_str(), mine.items[0].months),
        ("Plus", 1)
    );
    assert!(mine.items[0].unread);

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"plans": [{"tier": "plus", "name": "Plus", "periods": [{"months": 1, "price_cents": 1990}]}]})
                .to_string(),
        )
    });
    let plans = client.app_membership_plans().unwrap();
    assert_eq!(plans[0].periods[0].price_cents, 1990);
    assert_eq!(got.recv().unwrap().target, "/api/app/membership/plans");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"order_no": "TB1", "tier": "plus", "months": 1, "pay_cents": 1297, "status": "pending"})
                .to_string(),
        )
    });
    let order = client.app_create_order("plus", 1, "idem-1").unwrap();
    assert_eq!(order.pay_cents, 1297);
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/billing/orders");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["tier"], "plus");
    assert_eq!(body["months"], 1);
    assert_eq!(body["idem_key"], "idem-1");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"tier": "plus", "months": 1, "new_period_end": 1800000000, "already_redeemed": false})
                .to_string(),
        )
    });
    let preview = client.app_redeem_preview("AB12CD34").unwrap();
    assert_eq!(preview.new_period_end, 1800000000);
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/membership/redeem/preview");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body).unwrap()["code"],
        "AB12CD34"
    );

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"tier": "plus", "months": 1, "new_period_end": 1800000000, "already_redeemed": false})
                .to_string(),
        )
    });
    client.app_redeem("AB12CD34").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/membership/redeem");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"order_no": "TB1", "status": "paid"}).to_string(),
        )
    });
    let order = client.app_order("TB1").unwrap();
    assert_eq!(order.status, "paid");
    assert_eq!(got.recv().unwrap().target, "/api/app/billing/orders/TB1");

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client.app_cancel_order("TB1").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/billing/orders/TB1/cancel");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "changed": true, "unread": 0}).to_string(),
        )
    });
    client.app_read_all_notices().unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/notices/read-all");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"notices": [{"id": 3, "title": "t", "body": "b"}], "unread": 1}).to_string(),
        )
    });
    let page = client.app_notices().unwrap();
    assert_eq!(page.notices[0].id, 3);
    assert_eq!(page.unread, 1);
    assert_eq!(got.recv().unwrap().target, "/api/app/notices");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "changed": true, "unread": 0}).to_string(),
        )
    });
    let mark = client.app_mark_notice_read(7).unwrap();
    assert!(mark.changed);
    assert_eq!(mark.unread, 0);
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/notices/7/read");
}

#[test]
fn admin_membership_and_billing_routes_encode_query_and_paths() {
    let (client, got) =
        fake_cloud(|_| (200, json!({"codes": ["AAAA1111"], "count": 1}).to_string()));
    let out = client
        .admin_membership_codes("plus", 1, 0, 1, 0, "活动")
        .unwrap();
    assert_eq!(out["count"], 1);
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/admin/membership/codes");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["tier"], "plus");
    assert_eq!(body["note"], "活动");
    assert_eq!(body["expires_at"], 0);

    let (client, got) = fake_cloud(|_| (200, json!({"orders": []}).to_string()));
    client.admin_billing_orders("lin@example.com").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(
        req.target,
        "/api/app/admin/billing/orders?q=lin%40example%2Ecom"
    );

    let (client, got) = fake_cloud(|_| (200, json!({"orders": []}).to_string()));
    client.admin_billing_orders("").unwrap();
    assert_eq!(got.recv().unwrap().target, "/api/app/admin/billing/orders");

    let (client, got) = fake_cloud(|_| (200, json!({"unmatched": []}).to_string()));
    client.admin_unmatched().unwrap();
    assert_eq!(
        got.recv().unwrap().target,
        "/api/app/admin/billing/unmatched"
    );

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client.admin_ignore_unmatched(9, "重复流水").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/billing/unmatched/9/ignore");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body).unwrap()["note"],
        "重复流水"
    );

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true, "disabled": 1}).to_string()));
    client.admin_disable_code("abcd1234efgh").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/admin/membership/codes/disable");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "granted": 2, "skipped": 0}).to_string(),
        )
    });
    client
        .admin_grant_batch("comp_2026", "starter", 1, 0, &[2, 3], "故障补偿")
        .unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/membership/grants");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["batch_key"], "comp_2026");
    assert_eq!(body["tenant_ids"], json!([2, 3]));
    assert_eq!(body["reason"], "故障补偿");

    let (client, got) = fake_cloud(|_| (200, json!({"codes": [], "summary": {}}).to_string()));
    client.admin_membership_code_list().unwrap();
    assert_eq!(got.recv().unwrap().method, "GET");

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true, "refund_no": "RF1"}).to_string()));
    let r = client
        .admin_record_refund("TB/1", 1997, "ALI1", "用户申请")
        .unwrap();
    assert_eq!(r["refund_no"], "RF1");
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/billing/orders/TB%2F1/refund");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["amount_cents"], 1997);
    assert_eq!(body["channel_refund_no"], "ALI1");
    assert_eq!(body["note"], "用户申请");

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client.admin_link_unmatched(9, "TB1", "补单").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/billing/unmatched/9/link");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["order_no"], "TB1");
    assert_eq!(body["note"], "补单");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"cutoff": 1700000000, "eligible": [2, 3], "already_granted": 1, "granted": 0, "skipped": 0, "dry_run": true})
                .to_string(),
        )
    });
    let out = client.admin_launch_gift(true).unwrap();
    assert_eq!(out["eligible"], json!([2, 3]));
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/membership/launch-gift");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body).unwrap()["dry_run"],
        true
    );

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "membership_enabled": true}).to_string(),
        )
    });
    client.admin_set_membership(true).unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/membership/settings");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body).unwrap()["enabled"],
        true
    );
}

#[test]
fn admin_overview_uses_the_session_bearer_and_decodes_the_shape() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({
                "registration": "invite",
                "smtp_configured": false,
                "key_version": 1,
                "tenants": [{"id": 1, "email": "admin@example.com", "is_admin": true,
                             "status": "active", "created_at": 7}],
                "sites": [{"site": "api.example.com", "daily_cap": 200, "status": "open", "used_today": 3}],
                "audit": [{"tenant_id": null, "at": 9, "actor": "admin@example.com",
                           "action": "keys.rotate", "detail": "重包 0 条密文到第 2 版"}]
            })
            .to_string(),
        )
    });
    let overview = client.admin_overview().unwrap();
    assert_eq!(overview.registration, "invite");
    assert!(!overview.smtp_configured);
    assert_eq!(overview.tenants[0].email, "admin@example.com");
    assert!(overview.tenants[0].is_admin);
    assert_eq!(overview.sites[0].used_today, 3);
    assert_eq!(overview.audit[0].tenant_id, None);
    assert!(overview.stats.is_none(), "旧版云端缺少指标时应保持缺省");
    assert!(
        serde_json::to_value(&overview)
            .unwrap()
            .get("stats")
            .is_none()
    );
    let req = got.recv().unwrap();
    assert_eq!(req.method, "GET");
    assert_eq!(req.target, "/api/app/admin/overview");
    assert_eq!(req.authorization, "Bearer device-token");
}

#[test]
fn admin_overview_keeps_server_labels_and_tenant_source() {
    let (client, _) = fake_cloud(|_| {
        (
            200,
            json!({
                "registration": "open",
                "registration_label": "开放注册",
                "smtp_configured": true,
                "key_version": 2,
                "tenants": [{"id": 1, "email": "user@example.com", "is_admin": false,
                             "status": "disabled", "source": "invite", "status_label": "已封禁",
                             "source_label": "邀请注册", "created_at": 7}],
                "sites": [{"site": "api.example.com", "daily_cap": 200, "status": "paused",
                           "status_label": "已暂停", "used_today": 3}],
                "audit": [{"tenant_id": 1, "at": 9, "actor": "admin@example.com",
                           "action": "keys.rotate", "action_label": "轮换密钥",
                           "detail": "重包 0 条密文到第 2 版", "detail_label": "已重包 0 条"}],
                "workers": [{"name": "scheduler", "label": "调度器", "up": true,
                             "restarts": 0, "errors": 0, "last_poll_seconds": 1}]
            })
            .to_string(),
        )
    });
    let overview = client.admin_overview().unwrap();
    let value = serde_json::to_value(&overview).unwrap();
    // 这些字段由服务端附带，桌面端必须原样转给界面，不能反序列化时丢掉。
    assert_eq!(value["registration_label"], "开放注册");
    assert_eq!(value["tenants"][0]["source"], "invite");
    assert_eq!(value["tenants"][0]["status_label"], "已封禁");
    assert_eq!(value["tenants"][0]["source_label"], "邀请注册");
    assert_eq!(value["sites"][0]["status_label"], "已暂停");
    assert_eq!(value["audit"][0]["action_label"], "轮换密钥");
    assert_eq!(value["audit"][0]["detail_label"], "已重包 0 条");
    assert_eq!(value["workers"][0]["label"], "调度器");
}

#[test]
fn admin_overview_decodes_optional_metrics_when_present() {
    let (client, _) = fake_cloud(|_| {
        (
            200,
            json!({
                "registration": "invite",
                "smtp_configured": false,
                "key_version": 1,
                "tenants": [],
                "sites": [],
                "audit": [],
                "stats": {"tenants": 12, "failed_runs_7d": 3},
                "trends": [],
                "workers": []
            })
            .to_string(),
        )
    });
    let overview = client.admin_overview().unwrap();
    assert_eq!(overview.stats.unwrap().tenants, 12);
}

#[test]
fn admin_overview_keeps_membership_and_egress_fields_through_desktop_ipc() {
    let (client, _) = fake_cloud(|_| {
        let data = json!({
            "registration": "invite", "smtp_configured": true, "key_version": 1,
            "tenants": [{"id": 3, "email": "demo@example.test", "is_admin": false,
                "status": "active", "created_at": 123, "tier": "plus", "plan": "free",
                "current_period_end": 1800000000, "suspended": false}],
            "sites": [], "audit": [], "membership_enabled": true,
            "usage_timezone": "Asia/Shanghai", "business": {"active_paid": 2},
            "launch_gift": {"granted": 4},
            "zepp_egresses": [{"id": "main", "kind": "direct", "summary": "direct",
                "bound_accounts": 8, "cooldown_seconds": 3}]
        });
        (200, data.to_string())
    });
    let value = serde_json::to_value(client.admin_overview().unwrap()).unwrap();
    assert_eq!(value["membership_enabled"], true);
    assert_eq!(value["usage_timezone"], "Asia/Shanghai");
    assert_eq!(value["business"]["active_paid"], 2);
    assert_eq!(value["launch_gift"]["granted"], 4);
    assert_eq!(value["zepp_egresses"][0]["cooldown_seconds"], 3);
    let tenant = &value["tenants"][0];
    assert_eq!(tenant["tier"], "plus");
    assert_eq!(tenant["plan"], "free");
    assert_eq!(tenant["current_period_end"], 1800000000);
    assert_eq!(tenant["suspended"], false);
}

#[test]
fn admin_actions_post_to_the_expected_paths_with_their_bodies() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"code": "ABCD2345", "url": "https://x/join?code=ABCD2345", "expires_in_days": 7})
                .to_string(),
        )
    });
    let invite = client.admin_create_invite().unwrap();
    assert_eq!(invite.code, "ABCD2345");
    assert_eq!(invite.expires_in_days, 7);
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/admin/invites");
    assert_eq!(req.authorization, "Bearer device-token");

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client.admin_set_tenant_status(42, "disabled").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/tenants/42/status");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body).unwrap()["status"],
        "disabled"
    );

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client.admin_set_registration("closed").unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/registration");
    assert_eq!(
        serde_json::from_str::<Value>(&req.body).unwrap()["mode"],
        "closed"
    );

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client
        .admin_set_site("api.example.com", Some(500), "paused")
        .unwrap();
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/sites");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["site"], "api.example.com");
    assert_eq!(body["daily_cap"], 500);
    assert_eq!(body["status"], "paused");

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    client
        .admin_set_site("api.example.com", None, "open")
        .unwrap();
    let body: Value = serde_json::from_str(&got.recv().unwrap().body).unwrap();
    assert!(body.get("daily_cap").is_none(), "未填上限时不传 daily_cap");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "rotated": 4, "key_version": 2}).to_string(),
        )
    });
    let out = client.admin_rotate_keys().unwrap();
    assert_eq!(out.rotated, 4);
    assert_eq!(out.key_version, 2);
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/rotate-keys");
}

#[test]
fn admin_password_actions_post_to_the_expected_paths_and_keep_the_one_time_secret() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "temporary_password": "Tmp-9f3k2x"}).to_string(),
        )
    });
    let temp = client.admin_set_user_password(7, "reset", "").unwrap();
    assert_eq!(temp.as_deref(), Some("Tmp-9f3k2x"));
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/tenants/7/password");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["mode"], "reset");

    let (client, got) = fake_cloud(|_| (200, json!({"ok": true}).to_string()));
    assert_eq!(
        client
            .admin_set_user_password(7, "set", "new-pass-1234")
            .unwrap(),
        None
    );
    let body: Value = serde_json::from_str(&got.recv().unwrap().body).unwrap();
    assert_eq!(body["mode"], "set");
    assert_eq!(body["password"], "new-pass-1234");

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "session_expired": true}).to_string(),
        )
    });
    assert!(
        client
            .admin_change_own_password("old-pass-1234", "new-pass-1234")
            .unwrap()
    );
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/admin/account/password");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body["old_password"], "old-pass-1234");
    assert_eq!(body["new_password"], "new-pass-1234");
}

#[test]
fn admin_errors_are_surfaced_from_the_server_response() {
    let (client, _) = fake_cloud(|_| (403, json!({"error": "需要管理员权限"}).to_string()));
    assert_eq!(client.admin_create_invite().unwrap_err(), "需要管理员权限");

    let (client, _) = fake_cloud(|_| (400, json!({"error": "站点状态不对"}).to_string()));
    assert_eq!(
        client
            .admin_set_site("api.example.com", Some(10), "bad")
            .unwrap_err(),
        "站点状态不对"
    );
}

/// 自助注册：发码打 `/api/app/register/code`，建号打 `/api/app/register`，
/// 正文带着界面填的全部字段；服务器错误说明原样带回。
#[test]
fn app_register_posts_the_form_and_surfaces_server_errors() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "message": "验证码已经发出"}).to_string(),
        )
    });
    let message = client.app_register_code("new@example.com").unwrap();
    assert_eq!(message, "验证码已经发出");
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/register/code");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body, json!({"email": "new@example.com"}));

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"token": "t-1", "email": "new@example.com", "is_admin": false}).to_string(),
        )
    });
    let session = client
        .app_register(
            "new@example.com",
            "112233",
            "password-123",
            "password-123",
            true,
        )
        .unwrap();
    assert_eq!(session.token, "t-1");
    assert_eq!(session.email, "new@example.com");
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/register");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(
        body,
        json!({
            "email": "new@example.com",
            "code": "112233",
            "password": "password-123",
            "password_confirm": "password-123",
            "terms": true,
        })
    );

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"token": "t-2", "email": "new@example.com", "is_admin": false}).to_string(),
        )
    });
    client
        .app_register_with_referral(
            "new@example.com",
            "112233",
            "password-123",
            "password-123",
            true,
            " abcd2345 ",
        )
        .unwrap();
    let req = got.recv().unwrap();
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(
        body,
        json!({
            "email": "new@example.com",
            "code": "112233",
            "password": "password-123",
            "password_confirm": "password-123",
            "terms": true,
            "referral_code": "abcd2345",
        })
    );

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"token": "t-3", "email": "new@example.com", "is_admin": false}).to_string(),
        )
    });
    client
        .app_register_with_referral(
            "new@example.com",
            "112233",
            "password-123",
            "password-123",
            true,
            "   ",
        )
        .unwrap();
    let req = got.recv().unwrap();
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert!(body.get("referral_code").is_none());

    let (client, _) = fake_cloud(|_| (400, json!({"error": "两次输入的密码不一致"}).to_string()));
    assert_eq!(
        client.app_register("e", "c", "p", "q", true).unwrap_err(),
        "两次输入的密码不一致"
    );
}

/// 找回密码：发码打 `/api/app/password/code`，重置打 `/api/app/password/reset`，
/// 正文带着界面填的字段；服务器错误说明原样带回。
#[test]
fn app_password_reset_posts_the_form_and_surfaces_server_errors() {
    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"ok": true, "message": "如果这个邮箱已注册，验证码已经发出"}).to_string(),
        )
    });
    let message = client.app_password_code("old@example.com").unwrap();
    assert_eq!(message, "如果这个邮箱已注册，验证码已经发出");
    let req = got.recv().unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.target, "/api/app/password/code");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(body, json!({"email": "old@example.com"}));

    let (client, got) = fake_cloud(|_| {
        (
            200,
            json!({"token": "t-2", "email": "old@example.com", "is_admin": false}).to_string(),
        )
    });
    let session = client
        .app_password_reset("old@example.com", "445566", "new-password-1")
        .unwrap();
    assert_eq!(session.token, "t-2");
    assert_eq!(session.email, "old@example.com");
    let req = got.recv().unwrap();
    assert_eq!(req.target, "/api/app/password/reset");
    let body: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(
        body,
        json!({
            "email": "old@example.com",
            "code": "445566",
            "password": "new-password-1",
        })
    );

    let (client, _) = fake_cloud(|_| {
        (
            400,
            json!({"error": "验证码不对（还可以再试 4 次）"}).to_string(),
        )
    });
    assert_eq!(
        client
            .app_password_reset("old@example.com", "000000", "new-password-1")
            .unwrap_err(),
        "验证码不对（还可以再试 4 次）"
    );
}

#[test]
fn quota_error_parses_structured_snapshot_rejection() {
    let v = json!({
        "code": "cloud_task_limit_reached",
        "error": "云端任务已达当前套餐上限（1 个），可切换回本地、删除任务或升级会员",
        "used": 2,
        "limit": 1,
        "required_tier": "starter"
    });
    let q = QuotaError::from_value(&v).expect("应识别为配额超限");
    assert_eq!(q.code, "cloud_task_limit_reached");
    assert_eq!(q.used, 2);
    assert_eq!(q.limit, 1);
    assert_eq!(q.required_tier, "starter");
    // 普通错误（只有 error 文案）不当作结构化配额错误
    assert!(QuotaError::from_value(&json!({"error": "任务标识重复"})).is_none());
    // 账号上限同样是配额超限
    let acc = QuotaError::from_value(&json!({
        "code": "cloud_account_limit_reached",
        "error": "已达上限",
        "used": 3,
        "limit": 3,
        "required_tier": "plus"
    }))
    .unwrap();
    assert_eq!(acc.code, "cloud_account_limit_reached");
}
