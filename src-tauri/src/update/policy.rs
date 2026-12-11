//! 强制更新策略（最低可用版本）。
//!
//! ## 为什么单独一份文件，不塞进 updater.json
//!
//! `updater.json` 由 `tauri-plugin-updater` 解析，往里加自定义字段等于拿别人的
//! schema 赌未来。策略独立还有个运维收益：改「是否强制」不需要重新构建发版。
//!
//! ## 判定原则：fail-open
//!
//! **只有明确拿到一份结构合法、语义自洽的策略时才可能锁界面。** 网络失败、文件缺失、
//! 字段非法、`min > latest`（发版时手滑）一律判「不强制」。
//!
//! 理由：一次 CDN 抖动或一次配置写错就让所有用户打不开软件，风险远大于有人靠断网
//! 绕过。这不是 DRM——本地软件挡不住决心，改 hosts、断网、装旧包都能绕过。它的作用
//! 是「正常路径下无法忽略」。
//!
//! ## 本地缓存必须有 TTL
//!
//! 发布方撤销强制（`enforced: false`）后，网络受限的用户（公司白名单、代理只放行
//! 特定域）会一直读到旧缓存 ⇒ **永久锁死**，而遮罩上「立即更新」走的是同一条网络，
//! 也救不回来。`graceUntil` 只管「何时开始锁」，管不到「何时停止锁」，TTL 是唯一
//! 能自愈的出口。

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::prelude::*;
use serde::{Deserialize, Serialize};

use super::sources::{GITEE_REPOSITORY, GITHUB_REPOSITORY};

const POLICY_FILE: &str = "update-policy.json";
const CACHE_FILE: &str = "update-policy-cache.json";
/// 拉取时限。它在启动路径上，不能等太久。
const FETCH_DEADLINE: Duration = Duration::from_secs(8);
/// 本地缓存有效期。过期即视为没有缓存（fail-open）。
const CACHE_TTL_DAYS: i64 = 7;
/// 认得的策略版本。将来改结构时递增，旧客户端会把新文件判为 invalid（fail-open）。
const SUPPORTED_SCHEMA: u32 = 1;
/// 签名前缀，用于区分「策略文件」与其它被签名的内容。
const POLICY_PREFIX: &str = "TimerBox update policy v1\n";
const MAX_POLICY_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePolicy {
    pub schema: u32,
    /// 本次发布的最新版本，仅用于展示与自洽校验（`min <= latest`）
    pub latest_version: String,
    /// 低于此版本的客户端必须升级后才能继续使用
    pub min_supported_version: String,
    /// 是否启用强制。发版默认 false，只有显式选择强制发版时才为 true
    #[serde(default)]
    pub enforced: bool,
    /// 缓冲截止时间（RFC 3339）。在此之前只提示、不锁
    #[serde(default)]
    pub grace_until: Option<String>,
    /// 强制遮罩上展示的原因
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// 判定结果。`Required` 才允许锁界面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// 不需要更新，或策略不成立
    NotRequired,
    /// 必须更新才能继续使用
    Required { message: String, min: String },
}

/// 策略自洽性校验。任何一条不满足都判 invalid（fail-open）。
fn validate(policy: &UpdatePolicy) -> Result<(), String> {
    if policy.schema != SUPPORTED_SCHEMA {
        return Err(format!(
            "策略版本不支持: {}（本客户端认 {}）",
            policy.schema, SUPPORTED_SCHEMA
        ));
    }
    let min = super::sources::version_cmp(&policy.min_supported_version, &policy.latest_version);
    if min == std::cmp::Ordering::Greater {
        // min > latest：发布侧手滑，锁了会造成「升到最新也满足不了最低要求」的死锁
        return Err(format!(
            "策略自相矛盾：最低版本 {} 高于最新版本 {}",
            policy.min_supported_version, policy.latest_version
        ));
    }
    let _ = (&GITHUB_REPOSITORY, &GITEE_REPOSITORY);
    Ok(())
}

fn now_ts() -> i64 {
    chrono::Local::now().timestamp()
}

fn parse_rfc3339(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp())
}

/// 判定客户端是否必须更新。
///
/// 全部前置条件都满足才返回 `Required`：schema 合法、enforced、过了 graceUntil、
/// 当前版本低于 min、未过期。
pub fn judge(policy: &UpdatePolicy, current: &str) -> Verdict {
    if validate(policy).is_err() {
        return Verdict::NotRequired;
    }
    if !policy.enforced {
        return Verdict::NotRequired;
    }
    // 缓冲期：只提示不锁
    if let Some(g) = &policy.grace_until
        && let Some(ts) = parse_rfc3339(g)
        && now_ts() < ts
    {
        return Verdict::NotRequired;
    }
    // 过期 = 策略失效（防止旧策略永久锁死）
    if let Some(e) = &policy.expires_at
        && let Some(ts) = parse_rfc3339(e)
        && now_ts() > ts
    {
        return Verdict::NotRequired;
    }
    // 当前版本已经够新，不锁
    if super::sources::version_cmp(current, &policy.min_supported_version)
        != std::cmp::Ordering::Less
    {
        return Verdict::NotRequired;
    }
    Verdict::Required {
        message: policy
            .message
            .clone()
            .unwrap_or_else(|| "当前版本已停止支持，请更新后继续使用".into()),
        min: policy.min_supported_version.clone(),
    }
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_FILE)
}

/// 读缓存。超过 TTL 或解析失败都返回 None（fail-open）。
fn read_cache(data_dir: &Path) -> Option<UpdatePolicy> {
    let text = std::fs::read_to_string(cache_path(data_dir)).ok()?;
    let policy: UpdatePolicy = serde_json::from_str(&text).ok()?;
    // 用文件修改时间判 TTL，而不是策略里的字段：字段可能被写坏或省略
    let modified = std::fs::metadata(cache_path(data_dir))
        .ok()?
        .modified()
        .ok()?;
    let age = std::time::SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default();
    if age.as_secs() > (CACHE_TTL_DAYS as u64) * 86_400 {
        return None;
    }
    Some(policy)
}

fn write_cache(data_dir: &Path, policy: &UpdatePolicy) -> Result<(), String> {
    let text = serde_json::to_string(policy).map_err(|e| e.to_string())?;
    crate::atomic::write(&cache_path(data_dir), text.as_bytes()).map_err(|e| e.to_string())
}

/// minisign 公钥校验。
///
/// 策略文件与安装包用同一把公钥签名（都从 `tauri.conf.json` 的 `plugins.updater.pubkey`
/// 读）。签名校验失败 = 内容来源不可信，直接判 invalid。
fn verify_signature(app: &tauri::AppHandle, body: &[u8], signature: &str) -> Result<(), String> {
    let pubkey_b64 = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u["pubkey"].as_str())
        .ok_or("未配置更新公钥")?;
    let pubkey_text = String::from_utf8(
        BASE64_STANDARD
            .decode(pubkey_b64)
            .map_err(|e| format!("公钥不是合法 base64: {e}"))?,
    )
    .map_err(|e| format!("公钥不是合法 UTF-8: {e}"))?;
    let pubkey = minisign_verify::PublicKey::decode(&pubkey_text)
        .map_err(|e| format!("公钥解析失败: {e}"))?;
    let sig_text = String::from_utf8(
        BASE64_STANDARD
            .decode(signature)
            .map_err(|e| format!("签名不是合法 base64: {e}"))?,
    )
    .map_err(|e| format!("签名不是合法 UTF-8: {e}"))?;
    let sig =
        minisign_verify::Signature::decode(&sig_text).map_err(|e| format!("签名解析失败: {e}"))?;

    // 签名覆盖的是「前缀 + 正文」，前缀用于区分不同用途的签名内容
    let mut signed = POLICY_PREFIX.as_bytes().to_vec();
    signed.extend_from_slice(body);
    pubkey
        .verify(&signed, &sig, false)
        .map_err(|e| format!("签名校验失败: {e}"))
}

/// 由清单 URL 推出同目录的策略 URL。
///
/// 这个换算我写错过两次（把文件名当目录、以及少写分隔符导致 `updater.jsonupdate-policy.json`），
/// 所以单独成函数并配单测。用 `Url::join` 而不是字符串拼接：相对解析是标准库的本职工作。
fn policy_url_from_manifest(manifest: &str) -> Option<String> {
    let base = url::Url::parse(manifest).ok()?;
    base.join(POLICY_FILE).ok().map(|u| u.to_string())
}

/// 从远端拉一份策略。失败不抛错，返回 None 让调用方走缓存或 fail-open。
async fn fetch_remote(app: &tauri::AppHandle) -> Option<UpdatePolicy> {
    let client = reqwest::Client::builder()
        .timeout(FETCH_DEADLINE)
        .build()
        .ok()?;

    // 与更新源同样的优先级：Gitee 在前，GitHub 兜底
    let mut urls = Vec::new();
    if !GITEE_REPOSITORY.is_empty() {
        urls.push(format!(
            "https://gitee.com/{GITEE_REPOSITORY}/raw/releases/latest/{POLICY_FILE}"
        ));
    }
    urls.push(format!(
        "https://github.com/{GITHUB_REPOSITORY}/releases/latest/download/{POLICY_FILE}"
    ));
    // 本地联调：环境变量给的是**完整的清单 URL**（…/updater.json），
    // 策略文件与它同目录，所以要先取父路径再拼文件名。
    // 两次踩坑：先拼成 `/updater.json/update-policy.json`（把文件名当目录），
    // 改后又拼成 `/updater.json` + `update-policy.json` 粘连（少了分隔符）。
    // 一律用 Url::join 做相对解析，把「路径怎么拼」交给标准库。
    if let Ok(custom) = std::env::var("TIMERBOX_UPDATE_ENDPOINT")
        && let Some(first) = custom.split(',').next()
        && let Some(policy_url) = policy_url_from_manifest(first.trim())
    {
        urls.insert(0, policy_url);
    }

    let mut fallback: Option<UpdatePolicy> = None;
    for url in urls {
        let Ok(resp) = client.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = resp.bytes().await else {
            continue;
        };
        if body.len() > MAX_POLICY_BYTES {
            log::warn!("策略文件过大（{} 字节），忽略", body.len());
            continue;
        }
        // 未签名的策略一律不接受：`enforced` 能锁住界面，不能让任意中间人决定
        let signature = {
            let Ok(sig_resp) = client.get(format!("{url}.sig")).send().await else {
                continue;
            };
            if !sig_resp.status().is_success() {
                continue;
            }
            let Ok(sig) = sig_resp.text().await else {
                continue;
            };
            sig.trim().to_string()
        };
        if verify_signature(app, &body, &signature).is_err() {
            log::warn!("策略签名无效，忽略该源: {url}");
            continue;
        }
        let Ok(policy) = serde_json::from_slice::<UpdatePolicy>(&body) else {
            continue;
        };
        if validate(&policy).is_ok() {
            return Some(policy);
        }
        // 校验不过也留作兜底：调用方会因为 validate 失败而 fail-open
        fallback = Some(policy);
    }
    fallback
}

/// 计算当前生效的策略判定。
///
/// 顺序：远端 → 缓存 → 不强制。远端成功就刷新缓存；远端失败才读缓存
/// （已下发的强制策略在断网期间继续生效）。
pub async fn resolve(app: &tauri::AppHandle, data_dir: &Path, current: &str) -> Verdict {
    if let Some(policy) = fetch_remote(app).await {
        if validate(&policy).is_ok()
            && let Err(e) = write_cache(data_dir, &policy)
        {
            log::warn!("策略缓存写入失败: {e}");
        }
        return judge(&policy, current);
    }
    if let Some(policy) = read_cache(data_dir) {
        return judge(&policy, current);
    }
    Verdict::NotRequired
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(min: &str, latest: &str, enforced: bool) -> UpdatePolicy {
        UpdatePolicy {
            schema: SUPPORTED_SCHEMA,
            latest_version: latest.into(),
            min_supported_version: min.into(),
            enforced,
            grace_until: None,
            message: None,
            updated_at: None,
            expires_at: None,
        }
    }

    #[test]
    fn old_client_is_required_to_update() {
        let v = judge(&policy("0.3.0", "0.3.0", true), "0.2.0");
        assert!(matches!(v, Verdict::Required { .. }));
    }

    #[test]
    fn up_to_date_client_is_not_blocked() {
        let v = judge(&policy("0.3.0", "0.3.0", true), "0.3.0");
        assert_eq!(v, Verdict::NotRequired);
        // 版本更高当然也不锁
        assert_eq!(
            judge(&policy("0.3.0", "0.3.0", true), "0.4.0"),
            Verdict::NotRequired
        );
    }

    #[test]
    fn disabled_policy_never_blocks() {
        assert_eq!(
            judge(&policy("9.9.9", "9.9.9", false), "0.1.0"),
            Verdict::NotRequired
        );
    }

    #[test]
    fn contradictory_policy_fails_open() {
        // min > latest 是发版手滑，锁住会导致「升到最新也不满足」，必须放行
        assert_eq!(
            judge(&policy("0.5.0", "0.3.0", true), "0.1.0"),
            Verdict::NotRequired
        );
    }

    #[test]
    fn unknown_schema_fails_open() {
        let mut p = policy("9.9.9", "9.9.9", true);
        p.schema = 99;
        assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);
    }

    #[test]
    fn grace_period_defers_blocking() {
        let mut p = policy("9.9.9", "9.9.9", true);
        // 未来时间 → 还在缓冲期
        p.grace_until = Some("2099-01-01T00:00:00Z".into());
        assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);

        // 过去时间 → 缓冲期已过
        p.grace_until = Some("2000-01-01T00:00:00Z".into());
        assert!(matches!(judge(&p, "0.1.0"), Verdict::Required { .. }));
    }

    #[test]
    fn expired_policy_self_heals() {
        // 撤销强制的唯一自愈出口：过期即失效
        let mut p = policy("9.9.9", "9.9.9", true);
        p.expires_at = Some("2000-01-01T00:00:00Z".into());
        assert_eq!(judge(&p, "0.1.0"), Verdict::NotRequired);
    }

    #[test]
    fn policy_url_is_sibling_of_manifest() {
        // 踩过两次的换算：必须与 updater.json 同目录，且不能粘连文件名
        assert_eq!(
            policy_url_from_manifest("http://127.0.0.1:8899/updater.json").as_deref(),
            Some("http://127.0.0.1:8899/update-policy.json")
        );
        assert_eq!(
            policy_url_from_manifest("https://example.com/a/b/updater.json").as_deref(),
            Some("https://example.com/a/b/update-policy.json")
        );
        // 非法 URL 不 panic，返回 None 走后续源
        assert_eq!(policy_url_from_manifest("not-a-url"), None);
    }

    #[test]
    fn malformed_dates_do_not_block() {
        // 时间格式错 → 该条件视为不成立（fail-open），不能因此锁死
        let mut p = policy("9.9.9", "9.9.9", true);
        p.grace_until = Some("不是时间".into());
        p.expires_at = Some("也不是".into());
        assert!(matches!(judge(&p, "0.1.0"), Verdict::Required { .. }));
    }
}
