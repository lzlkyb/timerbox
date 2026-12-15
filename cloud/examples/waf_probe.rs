//! 只读探针：对一个站点跑一次「像浏览器一样」的 `/api/status`，验证 WAF 解算。
//!
//! **不带任何账号凭据，也不提交签到。** 用途是在站点换防护、换域名或改版之后，
//! 快速确认云端这条链路还能不能过：
//!
//! ```text
//! cargo run -p timerbox-cloud --example waf_probe -- https://anyrouter.top
//! cargo run -p timerbox-cloud --example waf_probe -- https://anyrouter.top --allow-private
//! cargo run -p timerbox-cloud --example waf_probe -- https://anyrouter.top --proxy http://127.0.0.1:7897
//! ```
//!
//! 走本机代理时要加 `--allow-private`：代理常把域名解析成内网段地址。`--proxy` 只在
//! 本机复核时用 —— 云端出站是直连，不读任何代理设置。

use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, SET_COOKIE};
use timerbox_cloud::http;
use timerbox_cloud::outbound::{self, SiteStatus};
use timerbox_cloud::waf::CookieJar;
use url::Url;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let Some(origin) = args.next() else {
        eprintln!("用法: waf_probe <站点地址> [--allow-private] [--proxy URL]");
        std::process::exit(2);
    };
    let rest: Vec<String> = args.collect();
    let allow_private = rest.iter().any(|a| a == "--allow-private");
    let proxy = rest
        .iter()
        .position(|a| a == "--proxy")
        .and_then(|i| rest.get(i + 1))
        .cloned();

    let base = match Url::parse(&origin) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("站点地址不合法: {e}");
            std::process::exit(2);
        }
    };
    let client = match proxy {
        Some(p) => match reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .proxy(match reqwest::Proxy::all(&p) {
                Ok(px) => px,
                Err(e) => {
                    eprintln!("代理地址不合法: {e}");
                    std::process::exit(2);
                }
            })
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("创建客户端失败: {e}");
                std::process::exit(1);
            }
        },
        None => match http::client_for(&origin, allow_private).await {
            Ok((c, _)) => c,
            Err(e) => {
                eprintln!("无法建立连接: {e}");
                std::process::exit(1);
            }
        },
    };
    let mut probe = outbound::Probe::new(&client, CookieJar::default());

    // 诊断：先看一趟原始响应。WAF 没反应时，光看「拿不到」分不清是 TLS 被拦、
    // 站点换页还是解码出错。
    match outbound::site_url(&base, outbound::SITE_STATUS_PATH) {
        Ok(url) => match client
            .get(url)
            .headers(outbound::browser_accept())
            .send()
            .await
        {
            Ok(res) => {
                let ct = res
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-")
                    .to_string();
                let cookies: Vec<String> = res
                    .headers()
                    .get_all(SET_COOKIE)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .map(|v| v.split(';').next().unwrap_or_default().to_string())
                    .collect();
                let status = res.status();
                let body = res.text().await.unwrap_or_default();
                println!("原始响应  {status}  {ct}  {} 字节", body.len());
                println!("  set-cookie {:?}", cookies);
                println!(
                    "  body       {:?}",
                    body.chars().take(160).collect::<String>()
                );
            }
            Err(e) => println!(
                "原始请求失败: {e}
详情: {e:?}"
            ),
        },
        Err(e) => println!("地址不合法: {e}"),
    }

    let status = outbound::probe_site(&mut probe, &base).await;

    let jar = probe.jar();
    let mut names: Vec<&str> = ["acw_tc", "cdn_sec_tc", "acw_sc__v2"]
        .into_iter()
        .filter(|n| jar.value(n).is_some())
        .collect();
    if names.is_empty() {
        names.push("(没有下发 cookie)");
    }
    println!("站点      {}", base);
    println!("拿到 cookie {}", names.join(", "));
    match status {
        Some(SiteStatus {
            checkin_enabled,
            turnstile_check,
            quota_per_unit,
            version,
        }) => {
            println!("能力探测  成功");
            println!("  版本           {}", version.as_deref().unwrap_or("-"));
            println!("  有签到活动     {}", flag(checkin_enabled));
            println!("  需要人机验证   {}", flag(turnstile_check));
            println!(
                "  额度换算       {}",
                quota_per_unit.map_or_else(|| "-".to_string(), |n| n.to_string())
            );
            println!();
            println!(
                "结论：{}",
                if turnstile_check == Some(true) {
                    "云端做不了（要人机验证），只能用本机"
                } else if checkin_enabled == Some(false) {
                    "站点没开签到活动"
                } else if checkin_enabled.is_none() {
                    "没有签到活动开关，多半是登录触发型，云端做不了"
                } else {
                    "可以交给云端执行"
                }
            );
        }
        None => {
            println!("能力探测  拿不到 /api/status（被挡、404，或返回的不是 JSON）");
            println!("结论：云端过不去，保持本机执行");
            std::process::exit(1);
        }
    }
}

fn flag(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "是",
        Some(false) => "否",
        None => "接口没给这个字段",
    }
}
