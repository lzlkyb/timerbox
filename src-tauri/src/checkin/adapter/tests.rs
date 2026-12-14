use super::*;

fn tpl() -> &'static SiteTemplate {
    crate::checkin::template::find("agentrouter.daily-login").unwrap()
}

/// 官网前端读取的字段形状：`{success, message, data}`，`data` 是用户对象。
fn body(id: i64, checked_in: bool) -> Value {
    serde_json::json!({
        "success": true, "message": "",
        "data": { "id": id, "username": "someone", "display_name": "someone", "quota": 1,
                  "checked_in": checked_in }
    })
}

#[test]
fn checked_in_true_is_a_checkin_receipt() {
    let r = classify_login_receipt(tpl(), &body(42, true), Some("42"));
    assert_eq!(
        r,
        Receipt::CheckedIn {
            receipt: "回执字段 checked_in 已返回（官网提示：签到成功，新增额度已到账）".into()
        }
    );
    assert!(receipt_to_outcome(r).is_success());
}

/// 只登录成功、没有签到证据：记「待确认」，不能当成成功。
#[test]
fn plain_login_success_is_unconfirmed() {
    let r = classify_login_receipt(tpl(), &body(42, false), Some("42"));
    assert!(matches!(r, Receipt::Unconfirmed { .. }));
    assert!(!receipt_to_outcome(r).is_success());
}

/// 官网没有返回 checked_in 字段时同样只是登录成功。
#[test]
fn missing_receipt_field_is_unconfirmed() {
    let b = serde_json::json!({ "success": true, "message": "", "data": { "id": 42 } });
    assert!(matches!(
        classify_login_receipt(tpl(), &b, Some("42")),
        Receipt::Unconfirmed { .. }
    ));
}

/// 「站点明确已签到」只认模板声明过的关键字。AgentRouter 的模板没有声明，
/// 所以任何 message 都不会被猜成已签到。
#[test]
fn already_checked_in_requires_a_declared_signal() {
    let b = serde_json::json!({
        "success": true, "message": "今日已签到", "data": { "id": 42, "checked_in": false }
    });
    assert!(matches!(
        classify_login_receipt(tpl(), &b, Some("42")),
        Receipt::Unconfirmed { .. }
    ));

    let mut with_signal = tpl().clone();
    let Action::Relogin {
        already_messages, ..
    } = &mut with_signal.action
    else {
        panic!("内置模板应是登录触发签到");
    };
    already_messages.push("已签到".into());
    assert_eq!(
        classify_login_receipt(&with_signal, &b, Some("42")),
        Receipt::AlreadyCheckedIn {
            evidence: "站点返回「今日已签到」".into()
        }
    );
}

#[test]
fn login_as_a_different_account_needs_reauth() {
    let r = classify_login_receipt(tpl(), &body(43, true), Some("42"));
    let outcome = receipt_to_outcome(r);
    assert!(outcome.pauses_task(), "账号不一致必须暂停任务");
    assert!(!outcome.is_success(), "别的账号签到了不能算这个账号成功");
}

#[test]
fn string_and_numeric_ids_compare_equal() {
    let b = serde_json::json!({ "success": true, "data": { "id": "42", "checked_in": true } });
    assert!(matches!(
        classify_login_receipt(tpl(), &b, Some("42")),
        Receipt::CheckedIn { .. }
    ));
}

#[test]
fn site_rejection_and_bind_result_are_not_logins() {
    let rejected = serde_json::json!({ "success": false, "message": "state is invalid" });
    assert_eq!(
        classify_login_receipt(tpl(), &rejected, None),
        Receipt::Rejected {
            detail: "站点拒绝了登录：state is invalid".into()
        }
    );
    let bind = serde_json::json!({ "success": true, "message": "bind", "data": {} });
    assert!(matches!(
        classify_login_receipt(tpl(), &bind, None),
        Receipt::Rejected { .. }
    ));
}

/// 登录发出去了、站点回绝：这与提交之前的「站点异常」不是一回事 ——
/// 必须落定业务日，否则下一个时间点会把同一次登录再发一遍。
#[test]
fn a_login_rejected_by_the_site_settles_the_day() {
    let rejected = serde_json::json!({ "success": false, "message": "state is invalid" });
    let outcome = receipt_to_outcome(classify_login_receipt(tpl(), &rejected, None));
    assert!(
        matches!(outcome, CheckinOutcome::Refused { .. }),
        "{outcome:?}"
    );
    assert!(outcome.settles_day(), "提交之后被拒要落定");
    assert!(!outcome.is_retryable(), "不能排回重试队列");
    assert!(outcome.is_failure(), "要让人知道");
}

#[test]
fn identity_is_extracted_and_masked() {
    let (id, label) = identity_of(tpl(), &body(42, true)["data"]).unwrap();
    assert_eq!(id, "42");
    assert_eq!(label, "s***e", "展示名只能以脱敏形式保留");
    assert!(identity_of(tpl(), &serde_json::json!({})).is_none());
}

#[test]
fn site_message_is_bounded() {
    let long = "x".repeat(1_000);
    assert_eq!(
        site_message(&Value::String(long)).chars().count(),
        MAX_SITE_MESSAGE
    );
}

#[test]
fn only_explicit_today_state_allows_a_decision() {
    let invalid = Ok(serde_json::json!({"status":500,"body":{"success":true,"data":{"id":42}}}));
    assert!(judge_self(&invalid).is_err());
    use serde_json::json;
    let status = StatusQuery {
        api: "/api/user/checkin".into(),
        done_field: "stats.checked_in_today".into(),
    };
    for flag in [true, false] {
        let response = json!({"status":200,"body":{"success":true,"data":{"enabled":true,"stats":{"checked_in_today":flag}}}});
        assert_eq!(today_state(&status, &response), Some(flag));
        for code in [401, 403, 429, 500] {
            let mut v = response.clone();
            v["status"] = json!(code);
            assert_eq!(today_state(&status, &v), None);
        }
    }
    for data in [
        json!({}),
        json!({"quota":42}),
        json!({"stats":{"checked_in_today":"false"}}),
        json!({"enabled":false,"stats":{"checked_in_today":false}}),
    ] {
        assert_eq!(
            today_state(
                &status,
                &json!({"status":200,"body":{"success":true,"data":data}})
            ),
            None
        );
    }
}

#[test]
fn relogin_requires_identity_and_an_explicit_flag() {
    for data in [
        serde_json::json!({"id":42,"checked_in":0}),
        serde_json::json!({"checked_in":true}),
    ] {
        let response = serde_json::json!({"success":true,"data":data});
        assert!(matches!(
            classify_login_receipt(tpl(), &response, Some("42")),
            Receipt::Unconfirmed { .. }
        ));
    }
}
