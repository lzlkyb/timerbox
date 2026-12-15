//! 阿里云盾（`acw_sc__v2`）挑战的纯计算解法，不依赖 JS 引擎。
//!
//! AnyRouter 这类 New API 站点在业务接口前挂了一层阿里云 WAF。没带 `acw_sc__v2`
//! cookie 时它回 **200 + 一段 HTML**（不是 4xx），页面里嵌着 `var arg1='40 位 hex';`。
//! 浏览器执行页面脚本，把 arg1 重排后与一个定值逐字节异或，写进 cookie 再重发。
//!
//! 两步都是纯字符串运算：
//! 1. `unsbox`：按 [`UNSBOX`] 里的位置表重排 arg1 的字符；
//! 2. `hexXor`：排列结果与 [`XOR_KEY`] 逐字节异或，输出小写 hex。
//!
//! 常量取自该挑战多年未变的公开实现，并用一个已知向量锁在测试里。上游一旦改算法，
//! [`solve`] 就会算出不匹配的值、WAF 继续拦截 —— 表现为「被拦截」，而不是「假装成功」。

use reqwest::header::{HeaderMap, HeaderValue, SET_COOKIE};

/// 位置表：1-based，表示取 arg1 的第几个字符放到当前位置。
const UNSBOX: [usize; 40] = [
    15, 35, 29, 24, 33, 16, 1, 38, 10, 9, 19, 31, 40, 27, 22, 23, 25, 13, 6, 11, 39, 18, 20, 8, 14,
    21, 32, 26, 2, 30, 7, 4, 17, 5, 3, 28, 34, 37, 12, 36,
];

/// 异或定值（20 字节的 hex 写法）。
const XOR_KEY: &str = "3000176000856006061501533003690027800375";

/// 挑战页体积上限：真实的 acw 页面只有几 KB，超过这个就不当成挑战页扫描。
const MAX_CHALLENGE_BYTES: usize = 256 * 1024;

/// 按位置表重排 + 定值异或。arg1 不合法（长度不对 / 非 hex）时返回 `None`。
pub fn solve(arg1: &str) -> Option<String> {
    if arg1.len() != UNSBOX.len() || !arg1.is_ascii() {
        return None;
    }
    let src = arg1.as_bytes();
    if !src.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let shuffled: Vec<u8> = UNSBOX.iter().map(|&p| src[p - 1]).collect();
    let key = XOR_KEY.as_bytes();
    let mut out = String::with_capacity(shuffled.len());
    for i in 0..UNSBOX.len() / 2 {
        let a = nibble(shuffled[2 * i])? << 4 | nibble(shuffled[2 * i + 1])?;
        let b = nibble(key[2 * i])? << 4 | nibble(key[2 * i + 1])?;
        out.push_str(&format!("{:02x}", a ^ b));
    }
    Some(out)
}

fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 从页面里取出 arg1（`var arg1='...'` / `arg1 = "..."`，允许空白）。
///
/// 逐字节扫描而不是上正则：这里只认一个固定形状，引正则进来不划算，也少一个依赖面。
pub fn arg1_of(html: &str) -> Option<&str> {
    if html.len() > MAX_CHALLENGE_BYTES {
        return None;
    }
    let mut at = 0;
    while let Some(off) = html[at..].find("arg1") {
        let after = at + off + 4;
        let rest = html[after..].trim_start();
        if let Some(rest) = rest.strip_prefix('=') {
            let rest = rest.trim_start();
            if let Some(quote) = rest
                .as_bytes()
                .first()
                .copied()
                .filter(|q| *q == b'\'' || *q == b'"')
            {
                let body = &rest[1..];
                if let Some(end) = body.as_bytes().iter().position(|b| *b == quote) {
                    let value = &body[..end];
                    if value.len() == UNSBOX.len()
                        && value.as_bytes().iter().all(|b| b.is_ascii_hexdigit())
                    {
                        return Some(value);
                    }
                }
            }
        }
        at = after;
    }
    None
}

/// 这个响应是不是 WAF 挑战页？是的话返回页面里的 arg1。
///
/// 判据是「不是 JSON、且能取出合法的 arg1」—— 只看状态码会漏，因为挑战页就是 200。
pub fn challenge_of<'a>(content_type: Option<&str>, body: &'a str) -> Option<&'a str> {
    if content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("json")) {
        return None;
    }
    arg1_of(body)
}

/// 页面要人机验证（Turnstile / reCAPTCHA / 短信码）。云端做不了，只能如实报。
pub fn needs_manual_verification(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    ["turnstile", "hcaptcha", "recaptcha"]
        .iter()
        .any(|k| lower.contains(k))
        || body.contains("人机验证")
        || body.contains("验证码")
}

/// 一次签到过程中的 cookie。凭据自带的会话打底，之后吸收响应下发的 `Set-Cookie`。
///
/// 为什么要自己管：WAF 解出来的 `acw_sc__v2` 必须跟同一批 `acw_tc` / `cdn_sec_tc`
/// 一起发出去，而 reqwest 这边没开 cookies feature。
#[derive(Debug, Default, Clone)]
pub struct CookieJar {
    pairs: Vec<(String, String)>,
}

impl CookieJar {
    /// 用凭据里的 `Cookie` 头打底（`name=value; name2=value2`）。
    pub fn from_header(raw: Option<&str>) -> Self {
        let mut jar = Self::default();
        if let Some(raw) = raw {
            for part in raw.split(';') {
                if let Some((name, value)) = part.split_once('=') {
                    jar.set(name.trim(), value.trim());
                }
            }
        }
        jar
    }

    /// 吸收响应里的所有 `Set-Cookie`：取 `name=value`，同名覆盖；`Max-Age=0` 视为删除。
    pub fn absorb(&mut self, headers: &HeaderMap) {
        for raw in headers.get_all(SET_COOKIE) {
            let Ok(line) = raw.to_str() else { continue };
            let Some((pair, attrs)) = line.split_once(';').map(|(p, a)| (p, Some(a))) else {
                continue;
            };
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty() {
                continue;
            }
            let dying = attrs.is_some_and(|a| {
                a.split(';').any(|attr| {
                    let attr = attr.trim().to_ascii_lowercase();
                    attr == "max-age=0" || attr == "max-age=-1"
                })
            });
            if dying || value.is_empty() {
                self.remove(name);
            } else {
                self.set(name, value);
            }
        }
    }

    pub fn set(&mut self, name: &str, value: &str) {
        match self.pairs.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.pairs.push((name.to_string(), value.to_string())),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.pairs.retain(|(k, _)| k != name);
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// 拼成 `Cookie` 头的值。
    pub fn header_value(&self) -> Option<HeaderValue> {
        if self.pairs.is_empty() {
            return None;
        }
        let joined = self
            .pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        HeaderValue::from_str(&joined).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 公开实现里的已知向量：arg1 → acw_sc__v2。
    #[test]
    fn known_vector_matches_the_reference_implementation() {
        let arg1 = "274E1264B626E35EEB058EECE01149F3496502CE";
        assert_eq!(
            solve(arg1).as_deref(),
            Some("664c59426b8a81e8e837ca070833106ec6c19310")
        );
        // 大小写不同的输入走同一条路径
        assert_eq!(solve(&arg1.to_lowercase()), solve(arg1));
    }

    #[test]
    fn malformed_arg1_is_rejected_not_panicked() {
        for bad in [
            "",
            "274E1264",                                  // 太短
            "274E1264B626E35EEB058EECE01149F3496502CE0", // 41 位
            "274E1264B626E35EEB058EECE01149F3496502CX",  // 非 hex
            "中文中文中文中文中文中文中文中文中文中文",  // 多字节
        ] {
            assert!(solve(bad).is_none(), "{bad:?} 不该算出结果");
        }
    }

    #[test]
    fn arg1_is_found_in_the_shapes_sites_actually_emit() {
        let hex = "274E1264B626E35EEB058EECE01149F3496502CE";
        for html in [
            format!("<script>var arg1='{hex}';</script>"),
            format!("<script>var arg1 = \"{hex}\"</script>"),
            format!("...var arg1\t=\r\n'{hex}';\nlocation.reload()"),
        ] {
            assert_eq!(arg1_of(&html), Some(hex), "没从 {html} 里取出 arg1");
        }
        // 只认带引号的形态：真实挑战页都是 JS 字面量，放宽只会增加误判
        assert!(arg1_of(&format!("arg1={hex}")).is_none());
    }

    #[test]
    fn arg1_lookup_ignores_unrelated_text() {
        assert!(arg1_of("<html>正常页面，没有挑战</html>").is_none());
        assert!(arg1_of("var args='123'; var arg1x='123';").is_none());
        // 值为空或长度不对时不认
        assert!(arg1_of("var arg1='';").is_none());
        assert!(
            arg1_of("var arg1='274E1264B626E35EEB058EECE01149F3496502CE').reload();").is_some()
        );
    }

    #[test]
    fn challenge_detection_skips_json_bodies() {
        let page = "var arg1='274E1264B626E35EEB058EECE01149F3496502CE';";
        assert!(challenge_of(Some("text/html; charset=utf-8"), page).is_some());
        assert!(challenge_of(None, page).is_some());
        // 接口正常返回的 JSON 里就算碰巧有 arg1 也不当成挑战
        assert!(challenge_of(Some("application/json"), page).is_none());
        assert!(challenge_of(Some("text/html"), "<html>hello</html>").is_none());
    }

    #[test]
    fn manual_verification_is_recognised() {
        assert!(needs_manual_verification(
            "<div class=\"cf-turnstile\"></div>"
        ));
        assert!(needs_manual_verification("<p>请完成人机验证</p>"));
        assert!(!needs_manual_verification("{\"success\":true}"));
    }

    #[test]
    fn jar_merges_and_overrides() {
        let mut jar = CookieJar::from_header(Some("session=old; acw_tc=a1"));
        assert_eq!(jar.value("session"), Some("old"));
        assert_eq!(jar.value("acw_tc"), Some("a1"));

        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("acw_tc=a2; Path=/; HttpOnly"),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("acw_sc__v2=v2; Path=/"),
        );
        headers.append(SET_COOKIE, HeaderValue::from_static("cdn_sec_tc=c1"));
        jar.absorb(&headers);
        assert_eq!(jar.value("acw_tc"), Some("a2"), "同名 cookie 应被覆盖");
        assert_eq!(jar.value("acw_sc__v2"), Some("v2"));
        assert_eq!(jar.value("session"), Some("old"), "没动过的不该丢");

        let rendered = jar.header_value().unwrap();
        let rendered = rendered.to_str().unwrap();
        assert!(rendered.contains("session=old"));
        assert!(rendered.contains("acw_tc=a2"));
        assert!(!rendered.contains("a1"));
    }

    #[test]
    fn jar_honours_deletions() {
        let mut jar = CookieJar::from_header(Some("keep=1; drop=2"));
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("drop=; Max-Age=0; Path=/"),
        );
        jar.absorb(&headers);
        assert!(jar.value("drop").is_none());
        assert_eq!(jar.value("keep"), Some("1"));
    }

    #[test]
    fn empty_jar_has_no_header() {
        assert!(CookieJar::default().header_value().is_none());
        assert!(CookieJar::from_header(Some("  ")).is_empty());
    }
}
