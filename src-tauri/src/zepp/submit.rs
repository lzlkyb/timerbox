//! 提交步数 + 回读校验。
//! 核心：把抓包来的 data_json 模板改日期/步数/设备ID，POST 回华米云端。

use anyhow::{Result, anyhow};
use chrono::Local;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::net::FallbackClient;
use crate::zepp::device::FAKE_DEVICE_ID;

const TEMPLATE: &str = include_str!("data_template.txt");

fn client() -> Result<FallbackClient> {
    Ok(FallbackClient::blocking(|b| {
        b.timeout(Duration::from_secs(15))
    })?)
}

/// 北京时间当天日期 YYYY-MM-DD。
pub(crate) fn beijing_today() -> String {
    // 机器在国内，Local 即北京时间；若部署海外需改用带时区的 chrono_tz
    Local::now().format("%Y-%m-%d").to_string()
}

/// 替换模板中的三个锚点：日期、步数、设备ID。
/// 模板是 URL 编码后的字符串，锚点也是编码形式，不能用 URL 解码后的值替换。
fn build_data_json(step: u32, device_id: &str) -> String {
    let today = beijing_today();
    let mut json = TEMPLATE.to_string();

    // 1. 日期：date%22%3A%222021-08-07%22 -> 今天
    let date_anchor = "date%22%3A%22";
    if let Some(pos) = json.find(date_anchor) {
        let start = pos + date_anchor.len();
        if let Some(end) = json[start..].find("%22%2C%22data") {
            json.replace_range(start..start + end, &today);
        }
    }

    // 2. 步数：ttl%5C%22%3A18272%2C%5C%22dis -> 目标值
    let step_anchor = "ttl%5C%22%3A";
    if let Some(pos) = json.find(step_anchor) {
        let start = pos + step_anchor.len();
        if let Some(end) = json[start..].find("%2C%5C%22dis") {
            json.replace_range(start..start + end, &step.to_string());
        }
    }

    // 3. 设备ID：模板里写死的假ID -> 真实ID（无条件替换，设备层已保证是真实 ID）
    json = json.replace(FAKE_DEVICE_ID, device_id);
    json
}

/// POST 提交步数。网络抖动重试 3 次（2s / 4s 退避），只对网络错误、超时、5xx、429 重试。
pub fn post_step(step: u32, app_token: &str, user_id: &str, device_id: &str) -> Result<()> {
    if device_id.trim().is_empty() || device_id.eq_ignore_ascii_case(FAKE_DEVICE_ID) {
        return Err(anyhow!("设备 ID 非法（空或模板假 ID），拒绝提交"));
    }
    let t = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let data_json = build_data_json(step, device_id);
    let rid = uuid::Uuid::new_v4();

    let body = format!(
        "userid={}&last_sync_data_time=1597306380&device_type=0&last_deviceid={}&data_json={}",
        user_id, device_id, data_json
    );
    let url = format!(
        "https://api-mifit-cn.huami.com/v1/data/band_data.json?&t={}&r={}",
        t, rid
    );
    let client = client()?;

    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 1..=3u32 {
        match client.send(|c| {
            c.post(&url)
                .header("apptoken", app_token)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body.clone())
        }) {
            Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>() {
                Ok(v) => {
                    if v.get("message").and_then(|x| x.as_str()) == Some("success") {
                        return Ok(());
                    }
                    // 业务层明确失败（如 token 无效），重试没有意义
                    return Err(anyhow!("提交步数失败: {}", v));
                }
                Err(e) => last_err = Some(anyhow!("解析提交响应失败: {}", e)),
            },
            Ok(resp) => {
                let code = resp.status().as_u16();
                let retriable = code >= 500 || code == 408 || code == 429;
                last_err = Some(anyhow!("提交步数 HTTP {}", code));
                if !retriable {
                    break;
                }
            }
            Err(e) => last_err = Some(anyhow!("请求失败: {}", e)),
        }
        if attempt < 3 {
            std::thread::sleep(Duration::from_secs(2 * attempt as u64));
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("提交步数失败（未知）")))
}

/// 回读云端当日步数 stp.ttl，用于闭环校验写入是否真的落库。
/// 只取第一个 data 行的 summary。
pub fn read_today_steps(app_token: &str, user_id: &str) -> Result<Option<u64>> {
    let today = beijing_today();
    let client = client()?;
    let resp = client.send(|c| {
        c.get("https://api-mifit-cn.huami.com/v1/data/band_data.json")
            .query(&[
                ("query_type", "detail"),
                ("from_date", today.as_str()),
                ("to_date", today.as_str()),
                ("device_type", "android_phone"),
                ("userid", user_id),
                ("appid", "428135909242707968"),
                ("country", "CN"),
                ("cv", "50818_6.14.0"),
                ("v", "2.0"),
                ("lang", "zh_CN"),
                ("timezone", "Asia/Shanghai"),
                ("channel", "Normal"),
                ("device", "android_35"),
            ])
            .header("apptoken", app_token)
            .header("appname", "com.xiaomi.hm.health")
            .header("app_name", "com.xiaomi.hm.health")
            .header("appplatform", "android_phone")
            .header("Accept", "application/json")
            .header(
                "User-Agent",
                "MiFit6.14.0 (2211133C; Android 15; Density/2.75)",
            )
            .header("v", "2.0")
            .header("country", "CN")
            .header("lang", "zh_CN")
            .header("timezone", "Asia/Shanghai")
            .header("cv", "50818_6.14.0")
            .header("channel", "Normal")
    })?;
    let body: serde_json::Value = resp.json()?;
    let rows = match body.get("data").and_then(|v| v.as_array()) {
        Some(r) => r,
        None => return Ok(None),
    };
    let first = match rows.first() {
        Some(r) => r,
        None => return Ok(None),
    };
    let summary_enc = match first.get("summary").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => return Ok(None),
    };
    let summary_bytes =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, summary_enc)?;
    let summary: serde_json::Value = serde_json::from_slice(&summary_bytes)?;
    Ok(summary
        .get("stp")
        .and_then(|s| s.get("ttl"))
        .and_then(|v| v.as_u64()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_replaces_all_three_anchors() {
        let json = build_data_json(20261, "AABBCCDDEEFF0011");
        assert!(!json.contains("DA932FFFFE8816E7"), "假设备ID未替换");
        assert!(json.contains("AABBCCDDEEFF0011"), "真实设备ID未写入");
        assert!(json.contains("ttl%5C%22%3A20261%2C%5C%22dis"), "步数未替换");
        assert!(
            json.contains(&format!("date%22%3A%22{}%22", beijing_today())),
            "日期未替换"
        );
    }

    #[test]
    fn rejects_fake_device_id_before_any_request() {
        // 假 ID 提交会得到 message=success 但第三方不同步，必须在发请求前拦掉
        let e = post_step(10_000, "token", "uid", FAKE_DEVICE_ID).unwrap_err();
        assert!(e.to_string().contains("设备 ID 非法"), "实际: {e}");

        let e2 = post_step(10_000, "token", "uid", "   ").unwrap_err();
        assert!(e2.to_string().contains("设备 ID 非法"), "实际: {e2}");
    }
}
