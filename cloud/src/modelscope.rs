//! 魔搭 ModelScope 签到协议（云端与桌面端共用）。
//!
//! 只接受用户主动从魔搭控制台生成的 `ms-` 访问令牌，不接触客户端本地文件，
//! 不伪造浏览器指纹。令牌经 `Cookie: m_session_id=` 发给魔搭自己的接口。
//! 用户从浏览器复制的整段 Cookie 串也认：统一用 [`session_id`] 取出
//! `m_session_id`，其余 Cookie 字段丢弃，不落盘、不外发。
//!
//! 魔搭没有独立签到按钮：**调用一次 `login/info` 就会触发当日签到，重复调用幂等**。
//! 因此这里把两件事分开：
//! - [`Api::status`](crate::后台签到::Api::status) 只读魔粒账单，不触发签到；
//! - claim 打 `login/info` 触发签到，随后回读账单确认到账金额。
//!
//! 成功判据以服务端账单为准：当日 `type=EARN` 且 `rule_key` 属于签到规则的记录
//! 才算到账；HTTP 401 是登录失效，403 是风控拦截，**不能**当成登录失效。

use serde_json::Value;

pub const ORIGIN: &str = "https://www.modelscope.cn";
pub const LOGIN_INFO: &str = "/api/v1/users/login/info";
pub const TRANSACTIONS: &str = "/openapi/v1/magicubes/transactions?page=1&page_size=50";
pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 每日签到发放的魔粒规则。其余 EARN（点赞、评论等）不并入签到收益。
const DAILY_RULES: [&str; 2] = ["daily_active", "aliyun_bindlogin"];

/// 令牌长度上限，与 `后台签到::valid` 的口径保持一致。
const MAX_TOKEN_LEN: usize = 4096;

/// 从用户粘贴的内容里取出 `m_session_id`。
///
/// 用户可能贴控制台生成的裸 `ms-` 令牌，也可能从浏览器复制整段 Cookie 串
/// （`Cookie: m_session_id=ms-xxx; others=...`）、只贴 `m_session_id=ms-xxx`，
/// 或值带双引号。这些都要认；其余 Cookie 一律丢弃，不给上游多发任何用户
/// 没打算交出的字段。看起来像 Cookie 串却没有 `m_session_id=` 时返回空串，
/// 交给 [`normalize`] 拒绝。
pub fn session_id(raw: &str) -> String {
    let s = raw.trim();
    let s = match s.split_once(':') {
        Some((head, rest)) if head.trim().eq_ignore_ascii_case("cookie") => rest.trim(),
        _ => s,
    };
    for part in s.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("m_session_id") {
            return value.trim().trim_matches('"').to_string();
        }
    }
    // 看起来是 Cookie 串（多段分号，或非 `ms-` 开头的 `key=value` 赋值）却
    // 没有 `m_session_id`：判空拒绝，不能把整串当作令牌发出去。
    if s.contains(';') || (s.contains('=') && !s.starts_with("ms-")) {
        return String::new();
    }
    s.trim_matches('"').trim().to_string()
}

/// 规整出可用的会话令牌（裸 `ms-` 形态）：空串、含空白/控制字符、超长都返回
/// `None`。所有校验入口（云端 `credentials::validate`、桌面 `daily_payload_check`、
/// 执行器构造请求）统一走这一条，避免出现「提示可以贴 Cookie、校验却不认」。
pub fn normalize(raw: &str) -> Option<String> {
    let token = session_id(raw);
    (!token.is_empty()
        && token.len() <= MAX_TOKEN_LEN
        && token.bytes().all(|b| b.is_ascii_graphic()))
    .then_some(token)
}

/// 兼容魔搭两套响应信封：大小写 `Success` 布尔值，或 `Code`/`code == 200`。
///
/// 没有信封（代理错误页、空响应）一律不算成功，避免把 200 的 HTML 当签到回执。
pub fn envelope_ok(v: &Value) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    if let Some(ok) = obj.get("Success").or_else(|| obj.get("success"))
        && let Some(ok) = ok.as_bool()
    {
        return ok;
    }
    match obj.get("Code").or_else(|| obj.get("code")) {
        Some(code) => code.as_i64() == Some(200) || code.as_str() == Some("200"),
        None => false,
    }
}

/// 取信封里的 `Data` / `data`，必须是对象。
pub fn data_of(v: &Value) -> Option<&Value> {
    let data = v.get("Data").or_else(|| v.get("data"))?;
    data.as_object()?;
    Some(data)
}

pub fn is_daily_reward(record: &Value, day: &str) -> bool {
    record["type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("EARN"))
        && record["gmt_created"].as_str().and_then(|s| s.get(..10)) == Some(day)
        && record["rule_key"].as_str().is_some_and(|key| {
            DAILY_RULES
                .iter()
                .any(|rule| key.eq_ignore_ascii_case(rule))
        })
}

/// 当日签到到账的魔粒合计。
///
/// 只认 `type=EARN`、`gmt_created` 北京时间当天、`rule_key` 属于 [`DAILY_RULES`]
/// 的记录；金额为 0 的到账记录也算到账（`Some(0.0)`）。一条都不匹配返回 `None`，
/// 调用方据此判「今日未签到」。
pub fn daily_amount(v: &Value, day: &str) -> Option<f64> {
    let records = data_of(v)?.get("records")?.as_array()?;
    let mut total = 0.0f64;
    let mut any = false;
    for record in records {
        if !is_daily_reward(record, day) {
            continue;
        }
        any = true;
        total += record.get("total_amount")?.as_f64().filter(|n| *n >= 0.0)?;
    }
    any.then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn session_id_accepts_bare_token_and_cookie_header() {
        assert_eq!(session_id("  ms-abc123  "), "ms-abc123");
        assert_eq!(
            session_id("Cookie: m_session_id=ms-abc123; other=x"),
            "ms-abc123"
        );
        assert_eq!(
            session_id("cookie: csrf_token=y; m_session_id=\"ms-abc123\""),
            "ms-abc123"
        );
        assert_eq!(session_id("m_session_id=ms-xyz"), "ms-xyz");
        // 没有 m_session_id 的 Cookie 串不猜：判空拒绝，避免把整串 Cookie 外发
        assert_eq!(session_id("other=x; ms-plain"), "");
        assert_eq!(session_id("csrf_token=only"), "");
    }

    #[test]
    fn normalize_accepts_cookie_but_rejects_other_cookie_strings() {
        assert_eq!(normalize("  ms-abc123  ").as_deref(), Some("ms-abc123"));
        assert_eq!(
            normalize("Cookie: m_session_id=ms-abc123; csrf_token=secret").as_deref(),
            Some("ms-abc123")
        );
        assert_eq!(
            normalize("m_session_id=\"ms-xyz\"").as_deref(),
            Some("ms-xyz")
        );
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("ms-abc 123"), None);
        assert_eq!(normalize("other=x; csrf_token=y"), None);
        assert_eq!(normalize(&"a".repeat(MAX_TOKEN_LEN + 1)), None);
    }

    #[test]
    fn envelope_accepts_both_cases_and_rejects_missing_or_failed() {
        assert!(envelope_ok(&json!({"Success": true, "Data": {}})));
        assert!(envelope_ok(&json!({"success": true, "data": {}})));
        assert!(envelope_ok(&json!({"Code": 200})));
        assert!(envelope_ok(&json!({"code": "200"})));
        assert!(!envelope_ok(&json!({"Success": false, "Code": 200})));
        assert!(!envelope_ok(&json!({"Code": 500})));
        assert!(!envelope_ok(&json!({})));
        assert!(!envelope_ok(&json!("<html>not json</html>")));
    }

    #[test]
    fn daily_amount_counts_only_todays_signin_rules() {
        let body = json!({
            "Success": true,
            "Data": {"records": [
                {"type":"EARN","gmt_created":"2026-12-20 08:00:00","rule_key":"daily_active","total_amount":200},
                {"type":"EARN","gmt_created":"2026-12-20 08:00:01","rule_key":"aliyun_bindlogin","total_amount":50},
                {"type":"EARN","gmt_created":"2026-12-19 08:00:00","rule_key":"daily_active","total_amount":200},
                {"type":"EARN","gmt_created":"2026-12-20 09:00:00","rule_key":"interaction_like","total_amount":2},
                {"type":"SPEND","gmt_created":"2026-12-20 10:00:00","rule_key":"daily_active","total_amount":10}
            ]}
        });
        assert_eq!(daily_amount(&body, "2026-12-20"), Some(250.0));
        let mut malformed = body.clone();
        malformed["Data"]["records"][0]["total_amount"] = Value::Null;
        assert_eq!(daily_amount(&malformed, "2026-12-20"), None);
        assert_eq!(daily_amount(&body, "2026-12-19"), Some(200.0));
        assert_eq!(daily_amount(&body, "2026-12-21"), None);
        assert_eq!(
            daily_amount(&json!({"Success":true,"Data":{}}), "2026-12-20"),
            None
        );
    }
}
