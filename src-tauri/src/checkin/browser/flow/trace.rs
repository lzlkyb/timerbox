use super::*;

pub(super) const NAV_TRACE: usize = 40;

/// 浏览器内部与无网络请求的地址，不参与白名单判断。
pub(super) const NON_NETWORK_SCHEMES: [&str; 7] = [
    "about:",
    "data:",
    "blob:",
    "chrome:",
    "chrome-error:",
    "edge:",
    "devtools:",
];

/// 一条被关注的接口请求的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiHit {
    pub session: String,
    pub request_id: String,
    /// 命中的接口前缀
    pub api: String,
    /// 请求方法。New API 一族的签到状态查询与签到动作是同一个路径，
    /// 不按方法区分就会把签到前那次 GET 当成签到回执。
    pub method: String,
    pub status: i64,
    /// 站点在 `Retry-After` 里要求至少隔多少秒再试（只认秒数写法）
    pub retry_after: Option<i64>,
    /// 请求在网络层失败或被拦截，没有响应可读
    pub failed: bool,
}

/// 命中指定前缀的最后一个成功响应；`method` 为 `None` 时不限方法。
/// 同一个接口被调用多次时以**最后一次**为准：前一次被站点限流、
/// 页面自己又重试成功时，结论该跟着成功的那一次走。
pub(super) fn last_hit<'a>(
    hits: &'a [ApiHit],
    api: &str,
    method: Option<&str>,
) -> Option<&'a ApiHit> {
    hits.iter().rev().find(|h| {
        h.api == api && !h.failed && method.is_none_or(|m| h.method.eq_ignore_ascii_case(m))
    })
}

/// 命中指定前缀的请求是否在网络层失败过。
pub(super) fn failed_hits(hits: &[ApiHit], api: &str, method: Option<&str>) -> bool {
    hits.iter().any(|h| {
        h.api == api && h.failed && method.is_none_or(|m| h.method.eq_ignore_ascii_case(m))
    })
}

/// `Retry-After` 响应头换成秒。只认秒数的写法；HTTP 日期格式不认，当作没给。
pub(super) fn retry_after_secs(headers: &Value) -> Option<i64> {
    headers
        .as_object()?
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))?
        .1
        .as_str()?
        .trim()
        .parse()
        .ok()
}

pub(super) fn path_of(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.path().to_string())
        .unwrap_or_default()
}

pub(super) fn is_non_network(url: &str) -> bool {
    NON_NETWORK_SCHEMES.iter().any(|s| url.starts_with(s))
}

/// 请求路径命受了哪个受关注的接口：取**最长**的那条，且必须在路径段边界上。
///
/// 独立签到类站点的状态查询接口往往以签到接口为前缀
/// （`/api/checkin/status` 对 `/api/checkin`）。只按「谁先出现在表里」来认，
/// 提交前的那次状态查询就会被当成签到回执。
pub(super) fn api_of<'a>(interest: &'a [String], path: &str) -> Option<&'a str> {
    interest
        .iter()
        .map(String::as_str)
        .filter(|p| {
            path == *p
                || path
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|p| p.len())
}
