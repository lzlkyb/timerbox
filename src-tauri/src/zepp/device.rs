//! 查询账号在 Zepp 云端绑定的真实设备 ID。
//! 上游 binds.json 已失效（全部返回 500），必须用 lists.json。
//! 拿到假 ID 会返回 success 但第三方不同步——这是刷步数最大的坑。
//!
//! 另外：华米对**从未绑定过任何设备**的账号会拦截向微信/支付宝的同步（提交接口照样
//! 返回 success）。这类账号可以自动绑定一个虚拟测试设备，效果与第三方站点
//! （bs.yanwan.store 等）一致，不需要用户把密码交给外部网站。

use anyhow::{Result, anyhow};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};

use crate::net::FallbackClient;

pub const FAKE_DEVICE_ID: &str = "DA932FFFFE8816E7";

const DEFAULT_BASE: &str = "https://api-mifit-cn.huami.com";

const UA: &str = "MiFit6.14.0 (2211133C; Android 15; Density/2.75)";

#[derive(Debug)]
pub struct Device {
    pub device_id: String,
    pub display_name: String,
    pub device_type: i32,
}

/// 确保拿到的设备信息：`auto_bound` 为 true 表示这个账号此前没有任何设备，
/// 本次刚刚自动绑定了一个虚拟测试设备（首次刷步才会发生）。
#[derive(Debug)]
pub struct Ensured {
    pub device: Device,
    pub auto_bound: bool,
}

/// 去掉历史遗留的引号与空白：旧登录代码把 JSON 字符串形式的 user_id 连引号存进缓存，
/// 带引号会让 `/users/{uid}/devices` 直接 403，也会让 MD5 派生出的设备 ID 变成另一个。
fn normalize_user_id(user_id: &str) -> &str {
    user_id.trim().trim_matches('"')
}

/// 虚拟设备 ID 与 MAC 由 userId 的 MD5 派生（与常见第三方站点一致）：
/// 同一账号每次得到同一个 ID，重试不会绑出一堆设备。
pub fn virtual_device_for(user_id: &str) -> (String, String) {
    // 历史登录代码把 JSON 字符串形式的 user_id 连引号一起存进缓存（"\"123\""），
    // 带引号算 MD5 会得到另一个设备 ID，且拼进路径变成 /users/"123"/devices 被拒 403。
    let user_id = normalize_user_id(user_id);
    let hash: String = Md5::digest(user_id.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let device_id = format!("DA{}", &hash[..14]);
    let mac = (0..6)
        .map(|i| hash[i * 2..i * 2 + 2].to_string())
        .collect::<Vec<_>>()
        .join(":");
    (device_id, mac)
}

/// 优先用已绑定设备；账号一个设备都没有且允许时，自动绑定一个虚拟测试设备，
/// 并回读确认服务端已启用它。
///
/// `auto_bind` 为 false 或绑定失败时，账号没有可用设备就返回 `Ok(None)` / `Err`，
/// 绝不用模板里的假 ID 凑数。
pub fn ensure_bound_device(
    app_token: &str,
    user_id: &str,
    auto_bind: bool,
) -> Result<Option<Ensured>> {
    ensure_bound_device_at(DEFAULT_BASE, app_token, user_id, auto_bind)
}

fn ensure_bound_device_at(
    base: &str,
    app_token: &str,
    user_id: &str,
    auto_bind: bool,
) -> Result<Option<Ensured>> {
    let user_id = normalize_user_id(user_id);
    if let Some(device) = get_bound_device_at(base, app_token, user_id)? {
        return Ok(Some(Ensured {
            device,
            auto_bound: false,
        }));
    }
    if !auto_bind {
        return Ok(None);
    }
    let device = bind_virtual_device_at(base, app_token, user_id)?;
    Ok(Some(Ensured {
        device,
        auto_bound: true,
    }))
}

/// 失败是否发生在「绑定测试设备」这一步（而不是查设备列表）。
///
/// 查询失败可能是 token 失效，重登一次有意义；绑定失败则重试没有意义，反复提交
/// 只会增加账号异常风险，调用方应直接报错而不是清缓存重新登录再绑一次。
pub fn is_bind_failure(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    msg.contains("添加测试设备失败") || msg.contains("测试设备未被服务端确认启用")
}

/// 查绑定设备列表，优先 device_type==0（手环/手表），否则取第一个。
pub fn get_bound_device(app_token: &str, user_id: &str) -> Result<Option<Device>> {
    get_bound_device_at(DEFAULT_BASE, app_token, user_id)
}

fn get_bound_device_at(base: &str, app_token: &str, user_id: &str) -> Result<Option<Device>> {
    let user_id = normalize_user_id(user_id);
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let client = FallbackClient::blocking(|b| b.timeout(Duration::from_secs(10)))?;

    let resp = client.send(|c| {
        c.get(format!("{base}/v1/device/lists.json"))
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
            .header("User-Agent", UA)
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
    let device = parse_device_item(it)?;
    Ok(Some(device))
}

/// 解析设备列表里的第一台（或指定）设备；校验 deviceid/mac 与假 ID 规则。
fn parse_device_item(it: &serde_json::Value) -> Result<Device> {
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
    Ok(Device {
        device_id,
        display_name: it
            .get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        device_type: it.get("device_type").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
    })
}

/// 列出账号下所有可用设备（供「指定设备」下拉选择）。返回顺序与默认挑选规则一致：
/// device_type==0 的手环/手表在前，其余在后。
pub fn list_devices(app_token: &str, user_id: &str, auto_bind: bool) -> Result<Vec<Device>> {
    let list = list_devices_at(DEFAULT_BASE, app_token, user_id)?;
    if !list.is_empty() || !auto_bind {
        return Ok(list);
    }
    // 没有设备且允许自动绑定：绑定虚拟设备后重新列一次，让下拉里能直接选到它
    let user_id = normalize_user_id(user_id);
    let bound = bind_virtual_device_at(DEFAULT_BASE, app_token, user_id)?;
    Ok(vec![bound])
}

fn list_devices_at(base: &str, app_token: &str, user_id: &str) -> Result<Vec<Device>> {
    let user_id = normalize_user_id(user_id);
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let client = FallbackClient::blocking(|b| b.timeout(Duration::from_secs(10)))?;
    let resp = client.send(|c| {
        c.get(format!("{base}/v1/device/lists.json"))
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
            .header("User-Agent", UA)
    })?;
    let body: serde_json::Value = resp.json()?;
    if body.get("code").and_then(|v| v.as_i64()) != Some(1) {
        return Err(anyhow!("查询设备列表失败: {}", body));
    }
    let items = body
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("设备列表响应缺少 data 数组"))?;
    let mut out: Vec<Device> = Vec::new();
    for it in items {
        if let Ok(d) = parse_device_item(it) {
            out.push(d);
        }
    }
    out.sort_by_key(|d| u8::from(d.device_type != 0));
    Ok(out)
}

/// 给没有设备的账号绑定一个虚拟测试设备（小米手环 2），并回读确认已启用。
/// 绑定失败不重试：反复提交只会增加账号异常的风险。
fn bind_virtual_device_at(base: &str, app_token: &str, user_id: &str) -> Result<Device> {
    let user_id = normalize_user_id(user_id);
    let (device_id, mac) = virtual_device_for(user_id);
    let display_name = "小米手环 2";
    let client = FallbackClient::blocking(|b| b.timeout(Duration::from_secs(10)))?;

    let resp = client.send(|c| {
        c.post(format!("{base}/users/{user_id}/devices"))
            .header("apptoken", app_token)
            .header("appplatform", "android_phone")
            .header("appname", "com.xiaomi.hm.health")
            .header("User-Agent", UA)
            .header("content-type", "application/json")
            .json(&serde_json::json!({
                "deviceId": device_id,
                "deviceType": 0,
                "deviceSource": 24,
                "macAddress": mac,
                "displayName": display_name,
                "activeStatus": 1,
                "bindingStatus": 1,
                "priority": 1,
            }))
    })?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().unwrap_or_default();
        return Err(anyhow!(
            "添加测试设备失败：HTTP {} {}",
            status.as_u16(),
            body.chars().take(200).collect::<String>()
        ));
    }

    // 回读确认：只有服务端已启用这个设备才允许继续上传，否则宁可直接失败
    let list = client.send(|c| {
        c.get(format!("{base}/users/{user_id}/devices"))
            .query(&[("enable", "true")])
            .header("apptoken", app_token)
            .header("User-Agent", UA)
    })?;
    if !list.status().is_success() {
        return Err(anyhow!(
            "测试设备未被服务端确认启用（查询返回 HTTP {}）",
            list.status().as_u16()
        ));
    }
    let body: serde_json::Value = list.json()?;
    let active = body
        .get("items")
        .and_then(|v| v.as_array())
        .map(|items| {
            items.iter().any(|it| {
                let id = it
                    .get("deviceId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.replace(':', "").to_uppercase());
                let enabled = match it.get("activeStatus") {
                    Some(v) => v.as_bool().unwrap_or(false) || v.as_i64() == Some(1),
                    None => false,
                };
                id.as_deref() == Some(device_id.as_str()) && enabled
            })
        })
        .unwrap_or(false);
    if !active {
        return Err(anyhow!("测试设备未被服务端确认启用，已停止上传"));
    }
    Ok(Device {
        device_id,
        display_name: display_name.to_string(),
        device_type: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn virtual_device_is_derived_from_user_id() {
        // md5("42") = a1d0c6e83f027327d8461063f4ac58a6
        let (id, mac) = virtual_device_for("42");
        assert_eq!(id, "DAA1D0C6E83F0273");
        assert_eq!(mac, "A1:D0:C6:E8:3F:02");
        // 同一账号每次相同
        assert_eq!(virtual_device_for("42"), (id, mac));
        assert_ne!(virtual_device_for("43").0, "DAA1D0C6E83F0273");
    }

    /// 记录一条请求：方法 + 路径
    #[derive(Clone)]
    struct Seen {
        method: String,
        target: String,
        body: String,
    }

    type Log = Arc<Mutex<Vec<Seen>>>;

    /// 极简本地上游：按路由应答，最多接 `max` 条请求
    fn server(
        max: usize,
        reply: impl Fn(&Seen) -> (u16, String) + Send + 'static,
    ) -> (String, Log) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for _ in 0..max {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let req = read_request(&mut stream);
                let (status, body) = reply(&req);
                seen.lock().unwrap().push(req);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://{addr}"), log)
    }

    fn read_request(stream: &mut std::net::TcpStream) -> Seen {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            let n = stream.read(&mut chunk).unwrap();
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut lines = head.lines();
        let first = lines.next().unwrap_or_default();
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let target = parts.next().unwrap_or_default().to_string();
        let len: usize = lines
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = buf[head_end..].to_vec();
        while body.len() < len {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
        Seen {
            method,
            target,
            body: String::from_utf8_lossy(&body).to_string(),
        }
    }

    const LISTS_ONE: &str = r#"{"code":1,"data":[{"device_type":0,"deviceid":"aa:bb:cc:dd:ee:ff:11","displayName":"手环"}]}"#;
    const LISTS_EMPTY: &str = r#"{"code":1,"data":[]}"#;

    #[test]
    fn bind_failures_are_distinguishable_from_lookup_failures() {
        let bind = anyhow!("添加测试设备失败：HTTP 403");
        let confirm = anyhow!("测试设备未被服务端确认启用，已停止上传");
        let lookup = anyhow!("查询设备列表失败: invalid token");
        assert!(is_bind_failure(&bind));
        assert!(is_bind_failure(&confirm));
        assert!(!is_bind_failure(&lookup));
    }

    #[test]
    fn legacy_quoted_user_id_is_normalized() {
        // 旧缓存里 user_id 带引号：既要算对设备 ID，也不能把引号拼进路径
        assert_eq!(virtual_device_for("\"42\""), virtual_device_for("42"));
        assert_eq!(normalize_user_id(" \"1200207079\" "), "1200207079");
    }

    #[test]
    fn legacy_quoted_user_id_binds_on_a_clean_path() {
        let (id, _) = virtual_device_for("42");
        let list = format!(r#"{{"items":[{{"deviceId":"{id}","activeStatus":1,"priority":1}}]}}"#);
        let (base, log) = server(3, move |req| {
            match (req.method.as_str(), req.target.split('?').next().unwrap()) {
                ("GET", p) if p.starts_with("/v1/device/lists.json") => {
                    (200, LISTS_EMPTY.to_string())
                }
                ("POST", "/users/42/devices") => (200, r#"{"code":1}"#.to_string()),
                ("GET", "/users/42/devices") => (200, list.clone()),
                _ => (404, "{}".to_string()),
            }
        });
        let got = ensure_bound_device_at(&base, "tok", "\"42\"", true)
            .unwrap()
            .unwrap();
        assert!(got.auto_bound);
        assert_eq!(got.device.device_id, id);
        assert_eq!(log.lock().unwrap()[1].target, "/users/42/devices");
    }

    #[test]
    fn existing_device_is_used_without_binding() {
        let (base, log) = server(1, |_| (200, LISTS_ONE.to_string()));
        let got = ensure_bound_device_at(&base, "tok", "42", true)
            .unwrap()
            .unwrap();
        assert!(!got.auto_bound);
        assert_eq!(got.device.device_id, "AABBCCDDEEFF11");
        assert_eq!(log.lock().unwrap().len(), 1, "已有设备不应再发绑定请求");
    }

    #[test]
    fn unbound_account_binds_and_confirms_a_virtual_device() {
        let (id, _) = virtual_device_for("42");
        let list = format!(r#"{{"items":[{{"deviceId":"{id}","activeStatus":1,"priority":1}}]}}"#);
        let (base, log) = server(3, move |req| {
            match (req.method.as_str(), req.target.split('?').next().unwrap()) {
                ("GET", p) if p.starts_with("/v1/device/lists.json") => {
                    (200, LISTS_EMPTY.to_string())
                }
                ("POST", "/users/42/devices") => (200, r#"{"code":1}"#.to_string()),
                ("GET", "/users/42/devices") => (200, list.clone()),
                _ => (404, "{}".to_string()),
            }
        });

        let got = ensure_bound_device_at(&base, "tok", "42", true)
            .unwrap()
            .unwrap();
        assert!(got.auto_bound, "空账号应走自动绑定");
        assert_eq!(got.device.device_id, id);
        assert_eq!(got.device.display_name, "小米手环 2");

        let log = log.lock().unwrap();
        assert_eq!(log.len(), 3, "查设备 → 绑定 → 回读确认");
        let bind = &log[1];
        assert_eq!(bind.method, "POST");
        let body: serde_json::Value = serde_json::from_str(&bind.body).unwrap();
        assert_eq!(body["deviceId"], id);
        assert_eq!(body["deviceType"], 0);
        assert_eq!(body["deviceSource"], 24);
        assert_eq!(body["displayName"], "小米手环 2");
        assert_eq!(body["activeStatus"], 1);
        assert_eq!(body["bindingStatus"], 1);
        assert_eq!(body["priority"], 1);
        assert!(body["macAddress"].as_str().unwrap().contains(':'));
    }

    #[test]
    fn auto_bind_off_leaves_unbound_account_unbound() {
        let (base, log) = server(1, |_| (200, LISTS_EMPTY.to_string()));
        assert!(
            ensure_bound_device_at(&base, "tok", "42", false)
                .unwrap()
                .is_none()
        );
        assert_eq!(log.lock().unwrap().len(), 1, "关闭时只查一次，不发绑定");
    }

    #[test]
    fn bind_rejection_is_reported_and_never_falls_back_to_fake_id() {
        let (base, _log) = server(2, move |req| {
            if req.target.starts_with("/v1/device/lists.json") {
                (200, LISTS_EMPTY.to_string())
            } else {
                (400, r#"{"message":"device limit"}"#.to_string())
            }
        });
        let err = ensure_bound_device_at(&base, "tok", "42", true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("添加测试设备失败"), "实际: {err}");
        assert!(err.contains("device limit"), "要带上上游原因: {err}");
    }

    #[test]
    fn bind_without_server_confirmation_fails() {
        let (base, _log) = server(3, move |req| match req.method.as_str() {
            "GET" if req.target.starts_with("/v1/device/lists.json") => {
                (200, LISTS_EMPTY.to_string())
            }
            "POST" => (200, "{}".to_string()),
            _ => (200, r#"{"items":[]}"#.to_string()),
        });
        let err = ensure_bound_device_at(&base, "tok", "42", true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("未被服务端确认启用"), "实际: {err}");
    }
}
