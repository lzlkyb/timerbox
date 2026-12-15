use super::*;

pub(super) const POLICY_FILE: &str = "update-policy.json";

pub(super) const CACHE_FILE: &str = "update-policy-cache.json";

/// 拉取时限。它在启动路径上，不能等太久。
pub(super) const FETCH_DEADLINE: Duration = Duration::from_secs(8);

/// 单个源的上限。失效的优先源不能一直拦截后面已经拿到的结果。
pub(super) const REQUEST_DEADLINE: Duration = Duration::from_secs(4);

/// 本地缓存有效期。过期即视为没有缓存（fail-open）。
pub(super) const CACHE_TTL_DAYS: i64 = 7;

pub(super) const MAX_POLICY_BYTES: usize = 32 * 1024;

pub(super) fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_FILE)
}

/// 缓存是否仍在有效期内。时间戳解析失败或落在未来都视为过期（fail-open）。
pub(super) fn cache_is_fresh(fetched_at: &str, now: i64) -> bool {
    let Some(at) = parse_rfc3339(fetched_at) else {
        return false;
    };
    let age = now - at;
    (0..=CACHE_TTL_DAYS * 86_400).contains(&age)
}

pub(super) fn read_cache(
    data_dir: &Path,
    app: &tauri::AppHandle,
    now: i64,
    current: &str,
) -> Option<Resolution> {
    let text = std::fs::read_to_string(cache_path(data_dir)).ok()?;
    let cached: CachedPolicy = serde_json::from_str(&text).ok()?;
    if !cache_is_fresh(&cached.fetched_at, now) {
        return None;
    }
    verify_signature(app, cached.body.as_bytes(), &cached.signature).ok()?;
    let policy: UpdatePolicy = serde_json::from_str(&cached.body).ok()?;
    validate_at(&policy, now).ok()?;
    Some(Resolution {
        policy,
        current: current.into(),
        source: "cache",
        fetched_at: parse_rfc3339(&cached.fetched_at)?,
    })
}

pub(super) fn write_cache(data_dir: &Path, body: &str, signature: &str) -> Result<(), String> {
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
pub(super) fn verify_signature(
    app: &tauri::AppHandle,
    body: &[u8],
    signature: &str,
) -> Result<(), String> {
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
pub(super) fn verify_with_pubkey(
    pubkey_b64: &str,
    body: &[u8],
    signature: &str,
) -> Result<(), String> {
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
pub(super) fn policy_url_from_manifest(manifest: &str) -> Option<String> {
    let base = url::Url::parse(manifest).ok()?;
    base.join(POLICY_FILE).ok().map(|u| u.to_string())
}

/// 候选策略地址。顺序只用于同时间戳时的优先级；真正的选择在 `prefer_policy`。
pub(super) fn policy_endpoints() -> Vec<String> {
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
                    log::info!("[UpdatePolicy] 采用源 {}", index + 1);
                    best = Some(candidate);
                }
            }
            Err(_) => log::warn!("[UpdatePolicy] 源 {} 不可用", index + 1),
        }
    }
    best
}

/// 缓存写入可能失败。内存里较新的签名策略不能被旧镜像覆盖，离线也不能续期。
pub(super) fn newest_local(
    memory: Option<Resolution>,
    disk: Option<Resolution>,
    now: i64,
) -> Option<Resolution> {
    let disk = disk.filter(|r| r.fresh(now));
    let Some(mut memory) = memory.filter(|r| r.fresh(now)) else {
        return disk;
    };
    if disk.as_ref().is_some_and(|d| {
        prefer_policy(&d.policy, &memory.policy)
            || (!prefer_policy(&memory.policy, &d.policy) && d.fetched_at >= memory.fetched_at)
    }) {
        return disk;
    }
    memory.source = "memory";
    Some(memory)
}

pub(in crate::update) async fn resolve(
    app: &tauri::AppHandle,
    data_dir: &Path,
    current: &str,
    memory: Option<Resolution>,
) -> Option<Resolution> {
    let fetched = tokio::time::timeout(FETCH_DEADLINE, fetch_remote(app)).await;
    let now = now_ts();
    let disk = read_cache(data_dir, app, now, current);
    let mut local = newest_local(memory, disk, now);
    let Ok(Some((policy, body, signature))) = fetched else {
        return local;
    };
    if let Some(previous) = &mut local
        && prefer_policy(&previous.policy, &policy)
    {
        if previous.source == "cache" {
            previous.source = "cache-newer";
        }
        return local;
    }
    if write_cache(data_dir, &body, &signature).is_err() {
        log::warn!("[UpdatePolicy] 缓存写入失败，继续使用已验签的内存策略");
    }
    Some(Resolution {
        policy,
        current: current.into(),
        source: "network",
        fetched_at: now,
    })
}
