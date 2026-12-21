use super::testkit::{sign_response, test_alipay};
use super::*;
use chrono::TimeZone;

#[test]
fn prices_match_the_plan_doc() {
    // 月 / 季(95折) / 半年(9折) / 年(8折)，单位分
    assert_eq!(period_price_cents(Tier::Starter, 1), Some(390));
    assert_eq!(period_price_cents(Tier::Starter, 3), Some(1112)); // 390*3*0.95=1111.5 → 1112
    assert_eq!(period_price_cents(Tier::Starter, 6), Some(2106));
    assert_eq!(period_price_cents(Tier::Starter, 12), Some(3744));
    assert_eq!(period_price_cents(Tier::Plus, 1), Some(690));
    assert_eq!(period_price_cents(Tier::Plus, 3), Some(1967)); // 690*3*.95=1966.5 → 1967
    assert_eq!(period_price_cents(Tier::Plus, 6), Some(3726));
    assert_eq!(period_price_cents(Tier::Plus, 12), Some(6624));
    assert_eq!(period_price_cents(Tier::Pro, 12), Some(12384));
    assert_eq!(period_price_cents(Tier::Max, 12), Some(23904));
    assert_eq!(period_price_cents(Tier::Free, 1), None);
    assert_eq!(period_price_cents(Tier::Plus, 2), None);
    // 首购特价仅四档付费档
    assert_eq!(first_purchase_cents(Tier::Starter), Some(99));
    assert_eq!(first_purchase_cents(Tier::Plus), Some(190));
    assert_eq!(first_purchase_cents(Tier::Pro), Some(390));
    assert_eq!(first_purchase_cents(Tier::Max), Some(690));
    assert_eq!(first_purchase_cents(Tier::Free), None);
}

#[test]
fn add_months_clamps_to_month_end() {
    let t = |y, m, d| Utc.with_ymd_and_hms(y, m, d, 10, 0, 0).unwrap().timestamp();
    // 1/31 + 1 月 = 2/28（非闰年）
    assert_eq!(
        Utc.timestamp_opt(add_months(t(2026, 1, 31), 1), 0)
            .unwrap()
            .date_naive(),
        NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()
    );
    // 2024 闰年 1/31 + 1 月 = 2/29
    assert_eq!(
        Utc.timestamp_opt(add_months(t(2024, 1, 31), 1), 0)
            .unwrap()
            .date_naive(),
        NaiveDate::from_ymd_opt(2024, 2, 29).unwrap()
    );
    // 3/31 + 3 月 = 6/30
    assert_eq!(
        Utc.timestamp_opt(add_months(t(2026, 3, 31), 3), 0)
            .unwrap()
            .date_naive(),
        NaiveDate::from_ymd_opt(2026, 6, 30).unwrap()
    );
    // 12/31 + 12 月 = 次年 12/31
    assert_eq!(
        Utc.timestamp_opt(add_months(t(2026, 12, 31), 12), 0)
            .unwrap()
            .date_naive(),
        NaiveDate::from_ymd_opt(2027, 12, 31).unwrap()
    );
    // 1/15 + 1 月 = 2/15（日期保留）
    assert_eq!(
        Utc.timestamp_opt(add_months(t(2026, 1, 15), 1), 0)
            .unwrap()
            .date_naive(),
        NaiveDate::from_ymd_opt(2026, 2, 15).unwrap()
    );
}

#[test]
fn yuan_to_cents_handles_real_forms() {
    assert_eq!(yuan_to_cents("0.93"), Some(93));
    assert_eq!(yuan_to_cents("6.90"), Some(690));
    assert_eq!(yuan_to_cents("12"), Some(1200));
    assert_eq!(yuan_to_cents("12.5"), Some(1250));
    assert_eq!(yuan_to_cents("-0.93"), Some(-93));
    assert_eq!(yuan_to_cents("0.01"), Some(1));
    assert_eq!(yuan_to_cents("0.00"), Some(0));
    assert_eq!(yuan_to_cents("abc"), None);
    assert_eq!(yuan_to_cents(""), None);
}

#[test]
fn signed_params_include_sign_type_and_normalize_pem() {
    let a = test_alipay("http://127.0.0.1");
    a.cfg.validate().unwrap();
    let biz = json!({"start_time":"2026-12-19 00:00:00","end_time":"2026-12-19 23:59:59","page_no":"1","page_size":"200"});
    let params = signed_params(
        &a.cfg,
        "alipay.data.bill.accountlog.query",
        &biz,
        "2026-12-19 12:00:00",
    )
    .unwrap();
    let names: Vec<&str> = params.iter().map(|(k, _)| k.as_str()).collect();
    for need in [
        "app_id",
        "method",
        "format",
        "charset",
        "sign_type",
        "timestamp",
        "version",
        "biz_content",
        "sign",
    ] {
        assert!(names.contains(&need), "缺参数 {need}");
    }
    // 签名对「不含 sign、按升序拼接、包含 sign_type」的串可验证
    let mut sorted: Vec<&(String, String)> = params.iter().filter(|(k, _)| k != "sign").collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let to_sign = sorted
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    assert!(to_sign.contains("sign_type=RSA2"));
    let sign = base64_decode(&params.last().unwrap().1).unwrap();
    let pub_key = RsaPublicKey::from(&a.private);
    use rsa::signature::Verifier;
    let verifier = rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(pub_key);
    let sig = rsa::pkcs1v15::Signature::try_from(sign.as_slice()).unwrap();
    verifier.verify(to_sign.as_bytes(), &sig).unwrap();
}

#[test]
fn response_signature_verifies_against_value_object_json() {
    let a = test_alipay("http://127.0.0.1");
    let node = json!({"code":"10000","msg":"Success","total_size":"0","detail_list":[]});
    let body = sign_response(
        &a.private,
        "alipay_data_bill_accountlog_query_response",
        &node,
    );
    assert!(verify_response(&a.cfg, &body, "alipay_data_bill_accountlog_query_response").unwrap());
    // 篡改金额后验签失败
    let tampered = body.replace("10000", "10001");
    assert!(
        !verify_response(
            &a.cfg,
            &tampered,
            "alipay_data_bill_accountlog_query_response"
        )
        .unwrap()
    );
    // 无 sign 返回 false
    assert!(
        !verify_response(
            &a.cfg,
            "{\"alipay_data_bill_accountlog_query_response\":{}}",
            "alipay_data_bill_accountlog_query_response"
        )
        .unwrap()
    );
}

#[test]
fn extract_response_object_handles_strings_with_braces() {
    let body = r#"{"x_response":{"a":"}not end{","b":{"c":1}},"sign":"s"}"#;
    let frag = extract_response_object(body, "x_response").unwrap();
    assert_eq!(frag, r#"{"a":"}not end{","b":{"c":1}}"#);
}

#[test]
fn extract_response_object_skips_same_text_inside_other_strings() {
    // 前面的字段值里出现同名字符串（带转义引号），不能把那段当成键截取
    let body = r#"{"msg":"note \"x_response\" here","x_response":{"code":"10000","nested":{"a":"}"}},"sign":"s"}"#;
    let frag = extract_response_object(body, "x_response").unwrap();
    assert_eq!(frag, r#"{"code":"10000","nested":{"a":"}"}}"#);
    // 只有作为字符串值出现、没有同名键时返回 None
    assert!(extract_response_object(r#"{"msg":"x_response"}"#, "x_response").is_none());
}

#[test]
fn parse_trans_dt_reads_beijing_time() {
    // 北京时间 19:34:42 = UTC 11:34:42
    let ts = parse_trans_dt("2026-12-19 19:34:42").unwrap();
    assert_eq!(
        ts,
        Utc.with_ymd_and_hms(2026, 12, 19, 11, 34, 42)
            .unwrap()
            .timestamp()
    );
    assert!(parse_trans_dt("bad").is_none());
}

#[test]
fn match_type_whitelist_parses_and_filters() {
    assert!(match_type_whitelist_from("").is_empty());
    assert!(match_type_whitelist_from(" , ").is_empty());
    let wl = match_type_whitelist_from(" 收款码 , 交易 ");
    assert_eq!(wl, vec!["收款码".to_string(), "交易".to_string()]);
    // 空白名单：不过滤（保持旧行为）
    assert!(match_type_allowed("转账", &[]));
    assert!(match_type_allowed("收款码", &wl));
    assert!(!match_type_allowed("转账", &wl));
    assert!(!match_type_allowed("", &wl));
}
