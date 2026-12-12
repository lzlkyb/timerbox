//! 强制更新策略（最低可用版本）。
//!
//! ## 为什么单独一份文件，不塞进 updater.json
//!
//! `updater.json` 由 `tauri-plugin-updater` 解析，往里加自定义字段等于拿别人的
//! schema 赌未来。策略独立还有个运维收益：改「是否强制」不需要重新构建发版。
//!
//! ## 判定原则：fail-open
//!
//! **只有明确拿到一份结构合法、语义自洽、签名有效的策略时才可能锁界面。**
//! 网络失败、文件缺失、字段非法、`min > latest`（发版时手滑）、签名不对、
//! 时间戳过期或落在未来，一律判「不强制」。
//!
//! 理由：一次 CDN 抖动或一次配置写错就让所有用户打不开软件，风险远大于有人靠断网
//! 绕过。这不是 DRM——本地软件挡不住决心，改 hosts、断网、装旧包都能绕过。它的作用
//! 是「正常路径下无法忽略」。
//!
//! ## 多源并发，按 `updatedAt` 选最新
//!
//! 只按源顺序取第一个有效策略是不够的：Gitee 镜像可能还在传上一版策略，而 GitHub
//! 已经撤销了强制。串行拿到旧的那份，会把已经该放行的用户继续锁住。所以所有源并发
//! 拉取，校验通过后按 `updatedAt` 取最新；时间戳相同保留源优先级。
//!
//! ## 本地缓存必须有 TTL，且要重新验签
//!
//! 发布方撤销强制（`enforced: false`）后，网络受限的用户（公司白名单、代理只放行
//! 特定域）会一直读到旧缓存 ⇒ **永久锁死**，而遮罩上「立即更新」走的是同一条网络，
//! 也救不回来。`graceUntil` 只管「何时开始锁」，管不到「何时停止锁」，TTL 是唯一
//! 能自愈的出口。缓存保存原始正文与签名，读回时重新验签，避免本地文件被改成
//! 「永久强制」。

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::prelude::*;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};

use super::sources::{GITEE_REPOSITORY, GITHUB_REPOSITORY};

const POLICY_FILE: &str = "update-policy.json";
const CACHE_FILE: &str = "update-policy-cache.json";
/// 拉取时限。它在启动路径上，不能等太久。
const FETCH_DEADLINE: Duration = Duration::from_secs(8);
/// 单个源的上限。失效的优先源不能一直拦截后面已经拿到的结果。
const REQUEST_DEADLINE: Duration = Duration::from_secs(4);
/// 本地缓存有效期。过期即视为没有缓存（fail-open）。
const CACHE_TTL_DAYS: i64 = 7;
const SUPPORTED_SCHEMA: u32 = 1;
const POLICY_PREFIX: &str = "TimerBox update policy v1\n";
const MAX_POLICY_BYTES: usize = 32 * 1024;
/// `updatedAt` 允许比本机时间快多少。系统时钟差几分钟很常见，超过这个值就当成
/// 可疑内容（fail-open），不给「把时间调到未来绕过 TTL」留口子。
const FUTURE_SKEW_SECS: i64 = 5 * 60;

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
    NotRequired,
    Required { message: String, min: String },
}

/// 一次判定的完整结果，`source` 只用于日志与排查。
#[derive(Debug, Clone)]
pub struct Resolution {
    pub verdict: Verdict,
    pub source: &'static str,
    pub current: String,
    pub latest: Option<String>,
}

impl Resolution {
    fn not_required(source: &'static str, current: &str, latest: Option<String>) -> Self {
        Self {
            verdict: Verdict::NotRequired,
            source,
            current: current.into(),
            latest,
        }
    }
}

/// 本地缓存：保存原始正文与签名，读回时重新验签。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedPolicy {
    fetched_at: String,
    body: String,
    signature: String,
}

fn now_ts() -> i64 {
    chrono::Local::now().timestamp()
}

fn parse_rfc3339(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp())
}

/// 严格解析 `x.y.z` / `vX.Y.Z`。非三段数字一律返回 None（策略作废，fail-open）。
fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw.trim();
    let s = s
        .strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s);
    let mut parts = s.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// 策略自洽性校验。任何一条不满足都判 invalid（fail-open）。
fn validate_at(policy: &UpdatePolicy, now: i64) -> Result<(), String> {
    if policy.schema != SUPPORTED_SCHEMA {
        return Err(format!(
            "策略版本不支持: {}（本客户端认 {}）",
            policy.schema, SUPPORTED_SCHEMA
        ));
    }
    let Some(min) = parse_version(&policy.min_supported_version) else {
        return Err(format!("最低版本号非法: {}", policy.min_supported_version));
    };
    let Some(latest) = parse_version(&policy.latest_version) else {
        return Err(format!("最新版本号非法: {}", policy.latest_version));
    };
    if min > latest {
        // min > latest：发布侧手滑，锁了会造成「升到最新也满足不了最低要求」的死锁
        return Err(format!(
            "策略自相矛盾：最低版本 {} 高于最新版本 {}",
            policy.min_supported_version, policy.latest_version
        ));
    }

    let updated = match policy.updated_at.as_deref() {
        Some(raw) => {
            Some(parse_rfc3339(raw).ok_or_else(|| format!("updatedAt 不是合法时间: {raw}"))?)
        }
        None => None,
    };
    if let Some(updated) = updated
        && updated > now + FUTURE_SKEW_SECS
    {
        return Err("updatedAt 落在未来，拒绝该策略".into());
    }
    if let Some(raw) = policy.grace_until.as_deref() {
        let grace = parse_rfc3339(raw).ok_or_else(|| format!("graceUntil 非法: {raw}"))?;
        if let Some(updated) = updated
            && grace < updated
        {
            return Err("graceUntil 早于 updatedAt，策略不合法".into());
        }
    }
    if let Some(raw) = policy.expires_at.as_deref() {
        let expires = parse_rfc3339(raw).ok_or_else(|| format!("expiresAt 非法: {raw}"))?;
        if let Some(updated) = updated
            && expires <= updated
        {
            return Err("expiresAt 不晚于 updatedAt，策略不合法".into());
        }
    }
    Ok(())
}

/// 判定客户端是否必须更新。
///
/// 全部前置条件都满足才返回 `Required`：schema 合法、enforced、过了 graceUntil、
/// 当前版本低于 min、未过期。
pub fn judge(policy: &UpdatePolicy, current: &str) -> Verdict {
    judge_at(policy, current, now_ts())
}

fn judge_at(policy: &UpdatePolicy, current: &str, now: i64) -> Verdict {
    if validate_at(policy, now).is_err() {
        return Verdict::NotRequired;
    }
    if !policy.enforced {
        return Verdict::NotRequired;
    }
    // 缓冲期：只提示不锁
    if let Some(g) = &policy.grace_until
        && let Some(ts) = parse_rfc3339(g)
        && now < ts
    {
        return Verdict::NotRequired;
    }
    // 过期 = 策略失效（防止旧策略永久锁死）
    if let Some(e) = &policy.expires_at
        && let Some(ts) = parse_rfc3339(e)
        && now > ts
    {
        return Verdict::NotRequired;
    }
    let Some(cur) = parse_version(current) else {
        return Verdict::NotRequired;
    };
    let Some(min) = parse_version(&policy.min_supported_version) else {
        return Verdict::NotRequired;
    };
    if cur >= min {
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

fn policy_timestamp(policy: &UpdatePolicy) -> Option<i64> {
    policy.updated_at.as_deref().and_then(parse_rfc3339)
}

/// 相同时间戳保留已有候选（即源列表里的更高优先级），避免镜像旧策略盖回新策略。
fn prefer_policy(candidate: &UpdatePolicy, current: &UpdatePolicy) -> bool {
    match (policy_timestamp(candidate), policy_timestamp(current)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_FILE)
}

/// 缓存是否仍在有效期内。时间戳解析失败或落在未来都视为过期（fail-open）。
fn cache_is_fresh(fetched_at: &str, now: i64) -> bool {
    let Some(at) = parse_rfc3339(fetched_at) else {
        return false;
    };
    let age = now - at;
    (0..=CACHE_TTL_DAYS * 86_400).contains(&age)
}

fn read_cache(data_dir: &Path, app: &tauri::AppHandle, now: i64) -> Option<UpdatePolicy> {
    let text = std::fs::read_to_string(cache_path(data_dir)).ok()?;
    let cached: CachedPolicy = serde_json::from_str(&text).ok()?;
    if !cache_is_fresh(&cached.fetched_at, now) {
        return None;
    }
    verify_signature(app, cached.body.as_bytes(), &cached.signature).ok()?;
    let policy: UpdatePolicy = serde_json::from_str(&cached.body).ok()?;
    validate_at(&policy, now).ok()?;
    Some(policy)
}

fn write_cache(data_dir: &Path, body: &str, signature: &str) -> Result<(), String> {
    let payload = serde_json::to_vec(&CachedPolicy {
        fetched_at: chrono::Local::now().to_rfc3339(),
        body: body.to_string(),
        signature: signature.to_string(),
    })
    .map_err(|e| e.to_string())?;
    crate::atomic::write(&cache_path(data_dir), &payload).map_err(|e| e.to_string())
}

/// minisign 公钥校验。
///
/// 策略文件与安装包用同一把公钥签名（都从 `tauri.conf.json` 的 `plugins.updater.pubkey`
/// 读）。签名覆盖「前缀 + 正文」，前缀用于区分不同用途的签名内容。
fn verify_signature(app: &tauri::AppHandle, body: &[u8], signature: &str) -> Result<(), String> {
    let pubkey_b64 = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u["pubkey"].as_str())
        .ok_or("未配置更新公钥")?;
    verify_with_pubkey(pubkey_b64, body, signature)
}

/// 纯函数形式的验签，便于用本地生成的策略文件做回归测试。
fn verify_with_pubkey(pubkey_b64: &str, body: &[u8], signature: &str) -> Result<(), String> {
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

/// 候选策略地址。顺序只用于同时间戳时的优先级；真正的选择在 `prefer_policy`。
fn policy_endpoints() -> Vec<String> {
    let mut urls = Vec::new();

    // 本地联调：环境变量给的是**完整的清单 URL**（…/updater.json），
    // 策略文件与它同目录，所以要先取父路径再拼文件名。
    // 两次踩坑：先拼成 `/updater.json/update-policy.json`（把文件名当目录），
    // 改后又拼成 `/updater.json` + `update-policy.json` 粘连（少了分隔符）。
    // 仅 debug 构建与诊断入口生效（见 `diag`）：正常启动的发布版只认写死的策略地址。
    if let Some(custom) = crate::diag::endpoint_override() {
        // 与清单相同的完整自定义源集合，非法地址也不能悄悄退回生产策略。
        return custom
            .split(',')
            .filter_map(|entry| policy_url_from_manifest(entry.trim()))
            .collect();
    }
    if !GITEE_REPOSITORY.is_empty() {
        urls.push(format!(
            "https://gitee.com/{GITEE_REPOSITORY}/raw/releases/latest/{POLICY_FILE}"
        ));
    }
    if !GITHUB_REPOSITORY.is_empty() {
        let github = format!(
            "https://github.com/{GITHUB_REPOSITORY}/releases/latest/download/{POLICY_FILE}"
        );
        // gh-proxy 是国内直连 GitHub 的兜底；它的地址形状是「前缀 + 完整 GitHub URL」。
        urls.push(format!("https://gh-proxy.com/{github}"));
        urls.push(github);
    }
    let mut seen = std::collections::HashSet::new();
    urls.retain(|u| seen.insert(u.clone()));
    urls
}

async fn fetch_limited(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    if response
        .content_length()
        .is_some_and(|len| len > MAX_POLICY_BYTES as u64)
    {
        return Err("策略文件超过长度上限".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if chunk.len() > MAX_POLICY_BYTES.saturating_sub(body.len()) {
            return Err("策略文件超过长度上限".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// 从一个源拉取策略：正文 + 同名 `.sig`，两者都成功才算这个源有效。
async fn fetch_one(
    client: &reqwest::Client,
    app: &tauri::AppHandle,
    url: &str,
    now: i64,
) -> Result<(UpdatePolicy, String, String), String> {
    let body = fetch_limited(client, url).await?;
    let signature = String::from_utf8(fetch_limited(client, &format!("{url}.sig")).await?)
        .map_err(|e| format!("签名不是 UTF-8: {e}"))?
        .trim()
        .to_string();
    if signature.is_empty() {
        return Err("策略签名为空".into());
    }
    verify_signature(app, &body, &signature)?;
    let text = std::str::from_utf8(&body).map_err(|e| format!("策略不是 UTF-8: {e}"))?;
    let policy: UpdatePolicy =
        serde_json::from_str(text).map_err(|e| format!("策略 JSON 解析失败: {e}"))?;
    validate_at(&policy, now)?;
    Ok((policy, text.to_string(), signature))
}

/// 并发拉取，等待各源在各自超时内返回，再按 `updatedAt` 选最新有效策略。
///
/// 某个源太慢不会拖垮其他源：每个请求有独立 timeout，整体再由 `resolve` 包一层
/// 8 秒兜底。
async fn fetch_remote(app: &tauri::AppHandle) -> Option<(UpdatePolicy, String, String)> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_DEADLINE)
        .build()
        .ok()?;
    let now = now_ts();
    let endpoints = policy_endpoints();
    let requests = endpoints.iter().map(|url| {
        let client = client.clone();
        let app = app.clone();
        let url = url.clone();
        async move {
            tokio::time::timeout(REQUEST_DEADLINE, fetch_one(&client, &app, &url, now))
                .await
                .map_err(|_| format!("拉取超时: {url}"))
                .and_then(|result| result)
        }
    });
    let results = join_all(requests).await;
    let mut best: Option<(UpdatePolicy, String, String)> = None;
    for (index, result) in results.into_iter().enumerate() {
        match result {
            Ok(candidate) => {
                if best
                    .as_ref()
                    .is_none_or(|(current, _, _)| prefer_policy(&candidate.0, current))
                {
                    log::info!("[UpdatePolicy] 采用源 {}: {}", index + 1, endpoints[index]);
                    best = Some(candidate);
                }
            }
            Err(error) => log::warn!("[UpdatePolicy] 源 {} 不可用: {}", index + 1, error),
        }
    }
    best
}

/// 计算当前生效的策略判定。
///
/// 顺序：远端 → 缓存 → 不强制。远端成功就刷新缓存；远端失败才读缓存
/// （已下发的强制策略在断网期间继续生效）。缓存也失效时明确放行。
pub async fn resolve(app: &tauri::AppHandle, data_dir: &Path, current: &str) -> Resolution {
    let now = now_ts();
    let cached = read_cache(data_dir, app, now);
    let fetched = tokio::time::timeout(FETCH_DEADLINE, fetch_remote(app)).await;
    if let Ok(Some((policy, body, signature))) = fetched {
        if let Some(cached) = cached
            .as_ref()
            .filter(|cached| prefer_policy(cached, &policy))
        {
            return Resolution {
                verdict: judge_at(cached, current, now),
                source: "cache-newer",
                current: current.into(),
                latest: Some(cached.latest_version.clone()),
            };
        }
        if let Err(e) = write_cache(data_dir, &body, &signature) {
            log::warn!("[UpdatePolicy] 缓存写入失败（不影响本次判定）: {e}");
        }
        let latest = Some(policy.latest_version.clone());
        return Resolution {
            verdict: judge_at(&policy, current, now),
            source: "network",
            current: current.into(),
            latest,
        };
    }
    if let Some(policy) = cached {
        let latest = Some(policy.latest_version.clone());
        return Resolution {
            verdict: judge_at(&policy, current, now),
            source: "cache",
            current: current.into(),
            latest,
        };
    }
    Resolution::not_required("network-miss", current, None)
}

/// 强制要求此刻能不能被满足。
///
/// `offered` 是清单里实际能下到的最新版本（清单说「已是最新」时为 `None`）。
/// 策略里的 `latest_version` 是发版时手写的，清单里的才是用户真能装到的：
/// 策略先于发版生效、或新版本被撤回时，照着它锁界面等于把用户锁在一个装不到的
/// 版本上 —— 点「立即更新」装到的还是低于最低要求的版本，重启后遮罩还在。
/// 这属于发版失误，与其它发版失误一样按 fail-open 处理。
pub fn requirement_reachable(min: &str, offered: Option<&str>) -> bool {
    let Some(offered) = offered else {
        return false;
    };
    // 清单里的版本号可能带 `v` 前缀（标签名的习惯），策略字段是严格解析过的
    let offered = offered.trim_start_matches(['v', 'V']);
    super::sources::version_cmp(offered, min) != std::cmp::Ordering::Less
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
