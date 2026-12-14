//! 查询账号在 Zepp 云端绑定的真实设备 ID。
//! 上游 binds.json 已失效（全部返回 500），必须用 lists.json。
//! 拿到假 ID 会返回 success 但第三方不同步——这是刷步数最大的坑。

use anyhow::{Result, anyhow};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::net::FallbackClient;

pub const FAKE_DEVICE_ID: &str = "DA932FFFFE8816E7";

pub struct Device {
    pub device_id: String,
    pub display_name: String,
    pub device_type: i32,
}

/// 查绑定设备列表，优先 device_type==0（手环/手表），否则取第一个。
pub fn get_bound_device(app_token: &str, user_id: &str) -> Result<Option<Device>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let client = FallbackClient::blocking(|b| b.timeout(Duration::from_secs(10)))?;

    let resp = client.send(|c| {
        c.get("https://api-mifit-cn.huami.com/v1/device/lists.json")
            .query(&[
                ("t", now.to_string()),
                ("callid", now.to_string()),
                ("userid", user_id.to_string()),
                ("device", "android_35".to_string()),
                ("device_type", "android_phone".to_string()),
                ("enableMultiDevice", "false".to_string()),
                ("v", "2.0".to_string()),
                ("lang", "zh_CN".to_string()),
                ("channel", "Normal".to_string()),
                ("country", "CN".to_string()),
                ("timezone", "Asia/Shanghai".to_string()),
                ("cv", "50813_6.14.0".to_string()),
            ])
            .header("Accept", "application/json")
            .header("Accept-Language", "zh-CN,zh;q=0.8")
            .header("Connection", "keep-alive")
            .header("app_name", "com.xiaomi.hm.health")
            .header("appname", "com.xiaomi.hm.health")
            .header("appplatform", "android_phone")
            .header("apptoken", app_token)
            .header(
                "User-Agent",
                "MiFit6.14.0 (2211133C; Android 15; Density/2.75)",
            )
    })?;

    let body: serde_json::Value = resp.json()?;
    if body.get("code").and_then(|v| v.as_i64()) != Some(1) {
        return Err(anyhow!("查询设备列表失败: {}", body));
    }
    let items = body
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("设备列表响应缺少 data 数组"))?;

    let pick = items
        .iter()
        .find(|it| it.get("device_type").and_then(|v| v.as_i64()) == Some(0))
        .or_else(|| items.first());

    let it = match pick {
        Some(it) => it,
        None => return Ok(None),
    };
    // 历史上这里兜底成 FAKE_DEVICE_ID，结果云端返回 success 但微信/支付宝不同步。
    // 宁可直接失败，也不要用假 ID 提交 —— 假成功比失败更难排查。
    let raw = it
        .get("deviceid")
        .or_else(|| it.get("mac"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("设备记录缺少 deviceid/mac，拒绝用假 ID 提交: {}", it))?;
    let device_id = raw.replace(':', "").to_uppercase();
    if device_id == FAKE_DEVICE_ID {
        return Err(anyhow!(
            "云端返回的正是模板里的假设备 ID，无法同步: {}",
            device_id
        ));
    }
    Ok(Some(Device {
        device_id,
        display_name: it
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        device_type: it.get("device_type").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
    }))
}
