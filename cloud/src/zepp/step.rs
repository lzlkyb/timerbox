use super::*;

pub(super) fn pick_device(body: &Value) -> Result<Option<(String, String)>> {
    if body["code"].as_i64() != Some(1) {
        return Err(anyhow!(
            "查询设备列表失败: {}",
            body["message"].as_str().unwrap_or("")
        ));
    }
    let items = body["data"]
        .as_array()
        .ok_or_else(|| anyhow!("设备列表响应缺少 data 数组"))?;
    let Some(it) = items
        .iter()
        .find(|it| it["device_type"].as_i64() == Some(0))
        .or_else(|| items.first())
    else {
        return Ok(None);
    };
    let raw = it["deviceid"]
        .as_str()
        .or_else(|| it["mac"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("设备记录缺少 deviceid/mac，拒绝用假 ID 提交"))?;
    let device_id = raw.replace(':', "").to_uppercase();
    // 假 ID 会返回 success 但第三方不同步：宁可失败，也不要假成功
    if device_id == FAKE_DEVICE_ID {
        return Err(anyhow!("云端返回的正是模板里的假设备 ID，无法同步"));
    }
    Ok(Some((
        device_id,
        it["displayName"].as_str().unwrap_or_default().to_string(),
    )))
}

pub(super) async fn get_bound_device(
    ep: &ZeppEndpoints,
    tokens: &Tokens,
) -> Result<Option<(String, String)>> {
    let now = Utc::now().timestamp().to_string();
    let resp = client()
        .get(format!("{}/v1/device/lists.json", ep.mifit))
        .query(&[
            ("t", now.as_str()),
            ("callid", now.as_str()),
            ("userid", tokens.user_id.as_str()),
            ("device", "android_35"),
            ("device_type", "android_phone"),
            ("enableMultiDevice", "false"),
            ("v", "2.0"),
            ("lang", "zh_CN"),
            ("channel", "Normal"),
            ("country", "CN"),
            ("timezone", "Asia/Shanghai"),
            ("cv", "50813_6.14.0"),
        ])
        .header("Accept", "application/json")
        .header("Accept-Language", "zh-CN,zh;q=0.8")
        .header("app_name", "com.xiaomi.hm.health")
        .header("appname", "com.xiaomi.hm.health")
        .header("appplatform", "android_phone")
        .header("apptoken", tokens.app_token.as_str())
        .header("User-Agent", UA_MIFIT)
        .send()
        .await?;
    pick_device(&resp.json().await.context("设备列表响应不是 JSON")?)
}

/// 替换模板里的三个锚点：日期、步数、设备 ID。模板是 URL 编码后的字符串，锚点也是编码形式。
pub(super) fn build_data_json(step: u32, device_id: &str, day: &str) -> String {
    let mut json = TEMPLATE.to_string();
    let replace_after = |json: &mut String, anchor: &str, end_marker: &str, value: &str| {
        if let Some(pos) = json.find(anchor) {
            let start = pos + anchor.len();
            if let Some(end) = json[start..].find(end_marker) {
                json.replace_range(start..start + end, value);
            }
        }
    };
    replace_after(&mut json, "date%22%3A%22", "%22%2C%22data", day);
    replace_after(&mut json, "ttl%5C%22%3A", "%2C%5C%22dis", &step.to_string());
    json.replace(FAKE_DEVICE_ID, device_id)
}

pub(super) async fn post_step(
    ep: &ZeppEndpoints,
    step: u32,
    tokens: &Tokens,
    device_id: &str,
    day: &str,
) -> Result<()> {
    if device_id.trim().is_empty() || device_id.eq_ignore_ascii_case(FAKE_DEVICE_ID) {
        return Err(anyhow!("设备 ID 非法（空或模板假 ID），拒绝提交"));
    }
    let t = chrono::Utc::now().timestamp_millis();
    let data_json = build_data_json(step, device_id, day);
    let rid = uuid::Uuid::new_v4();
    let url = format!("{}/v1/data/band_data.json?&t={t}&r={rid}", ep.mifit);
    let body = format!(
        "userid={}&last_sync_data_time=1597306380&device_type=0&last_deviceid={}&data_json={}",
        tokens.user_id, device_id, data_json
    );
    let mut last_err = anyhow!("提交步数失败（未知）");
    for attempt in 1..=3u32 {
        let res = client()
            .post(&url)
            .header("apptoken", tokens.app_token.as_str())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body.clone())
            .send()
            .await;
        match res {
            Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                Ok(v) if v["message"].as_str() == Some("success") => return Ok(()),
                // 业务层明确失败（如 token 无效），重试没有意义
                Ok(v) => return Err(anyhow!("提交步数失败: {v}")),
                Err(e) => last_err = anyhow!("解析提交响应失败: {e}"),
            },
            Ok(resp) => {
                let code = resp.status().as_u16();
                last_err = anyhow!("提交步数 HTTP {code}");
                // 只对网络错误、超时、5xx、429 重试
                if !(code >= 500 || code == 408 || code == 429) {
                    break;
                }
            }
            Err(e) => last_err = anyhow!("请求失败: {e}"),
        }
        if attempt < 3 {
            tokio::time::sleep(Duration::from_secs(2 * u64::from(attempt))).await;
        }
    }
    Err(last_err)
}

pub(super) async fn read_today_steps(
    ep: &ZeppEndpoints,
    tokens: &Tokens,
    day: &str,
) -> Result<Option<u64>> {
    let resp = client()
        .get(format!("{}/v1/data/band_data.json", ep.mifit))
        .query(&[
            ("query_type", "detail"),
            ("from_date", day),
            ("to_date", day),
            ("device_type", "android_phone"),
            ("userid", tokens.user_id.as_str()),
            ("appid", "428135909242707968"),
            ("country", "CN"),
            ("cv", "50818_6.14.0"),
            ("v", "2.0"),
            ("lang", "zh_CN"),
            ("timezone", "Asia/Shanghai"),
            ("channel", "Normal"),
            ("device", "android_35"),
        ])
        .header("apptoken", tokens.app_token.as_str())
        .header("appname", "com.xiaomi.hm.health")
        .header("app_name", "com.xiaomi.hm.health")
        .header("appplatform", "android_phone")
        .header("Accept", "application/json")
        .header("User-Agent", UA_MIFIT)
        .header("v", "2.0")
        .header("country", "CN")
        .header("lang", "zh_CN")
        .header("timezone", "Asia/Shanghai")
        .header("cv", "50818_6.14.0")
        .header("channel", "Normal")
        .send()
        .await?;
    let body: Value = resp.json().await.context("回读响应不是 JSON")?;
    let summary_enc = body["data"][0]["summary"].as_str();
    let Some(summary_enc) = summary_enc else {
        return Ok(None);
    };
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(summary_enc)
        .context("回读 summary 不是合法 base64")?;
    let summary: Value = serde_json::from_slice(&bytes).context("回读 summary 不是 JSON")?;
    Ok(summary["stp"]["ttl"].as_u64())
}
