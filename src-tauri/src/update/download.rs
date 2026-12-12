//! 下载编排：重新获取最新清单 → 多源竞速 → 验签 → 缓存；取消不丢续传残片。
use super::*;

#[derive(Debug)]
pub(super) struct DownloadFailure {
    pub message: String,
    pub kind: &'static str,
}

impl DownloadFailure {
    fn new(message: impl Into<String>, kind: &'static str) -> Self {
        Self {
            message: message.into(),
            kind,
        }
    }
}

/// 用可取消的 future 包住整轮下载；取消时 drop 请求，保留带身份前缀的 `.part`。
async fn cancellable<T>(
    future: impl std::future::Future<Output = T>,
) -> Result<T, DownloadFailure> {
    tokio::select! {
        result = future => Ok(result),
        _ = async {
            loop {
                if CANCELLED.load(Ordering::SeqCst) { break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } => Err(DownloadFailure::new("下载已取消", "cancelled")),
    }
}

pub(super) async fn run(app: &AppHandle) -> Result<(), DownloadFailure> {
    let dir = data_dir(app);
    // 用户看到 available 后可能过很久才下载，版本期间可能被撤回，必须重新查。
    let (updates, custom) = cancellable(sources::check_all_with_origin(app))
        .await?
        .map_err(|(message, kind)| DownloadFailure::new(message, kind))?;
    let Some(newest) = updates.first().map(|u| u.version.clone()) else {
        // 不是清单有问题：是那个版本已经不再提供了。分类要如实，界面上才能给出
        // 对得上的解释（「清单格式有误」会把人引去查发布配置）
        return Err(DownloadFailure::new(
            "这个版本已不再提供，当前已是最新版本",
            "up-to-date",
        ));
    };
    let same_version: Vec<_> = updates
        .into_iter()
        .filter(|u| u.version == newest)
        .collect();
    let info = info_of(&same_version[0]);
    lock_session().latest = Some(info.clone());
    publish(
        app,
        UpdateState {
            phase: "downloading".into(),
            info: Some(info.clone()),
            ..Default::default()
        },
    );

    let candidates = sources::download_candidates(same_version, custom);
    let race_sources = build_sources(&candidates)?;
    let partial = cache::partial_path(&dir);
    let mut last_emit = std::time::Instant::now();
    let mut current_source = 0;
    let outcome = cancellable(race::download(
        &race_sources,
        &partial,
        None,
        |index, downloaded, total, speed| {
            if index != current_source {
                current_source = index;
                let _ = app.emit("update:switch-source", index + 1);
            }
            if last_emit.elapsed() >= Duration::from_millis(250) {
                last_emit = std::time::Instant::now();
                // 查询与事件共享真相，窗口重建时不能退回 0 字节。
                {
                    let mut state = LAST_STATE.lock().unwrap_or_else(|e| e.into_inner());
                    state.downloaded = downloaded as u64;
                    state.total = total.unwrap_or(0);
                }
                let _ = app.emit(
                    "update:progress",
                    serde_json::json!({
                        "downloaded": downloaded, "total": total.unwrap_or(0),
                        "bytesPerSec": if speed.is_finite() { speed } else { 0.0 },
                    }),
                );
            }
        },
        |index, bytes| {
            let update = candidates[index].clone();
            async move {
                tokio::task::spawn_blocking(move || {
                    update
                        .verify(&bytes)
                        .map_err(|e| PackageDownloadError::Verify(e.to_string()))?;
                    Ok(bytes)
                })
                .await
                .map_err(|e| PackageDownloadError::Network {
                    message: e.to_string(),
                    retryable: false,
                })?
            }
        },
    ))
    .await?;
    let (index, bytes) = outcome.map_err(|error| {
        DownloadFailure::new(format!("下载或校验更新失败: {error}"), error.kind())
    })?;

    let update = candidates[index].clone();
    let save_path = cache::package_path(&dir);
    let meta = update.clone();
    let to_persist = bytes.clone();
    // 包已验证。缓存线程失败也不能丢掉本次可安装的内存包。
    let persisted = tokio::task::spawn_blocking(move || {
        cache::persist_package(&save_path, &meta.version, &meta.signature, &to_persist)
            .and_then(|()| cache::save_metadata(&save_path, &meta))
    })
    .await;
    if !matches!(persisted, Ok(Ok(()))) {
        log::warn!("[Update] 更新包缓存失败（不影响安装）: {persisted:?}");
    }
    let _ = tokio::fs::remove_file(&partial).await;
    let total = bytes.len() as u64;
    log::info!("更新包下载完成，{} 字节（源 {}）", total, index + 1);
    lock_session().staged = Some(StagedUpdate { update, bytes });
    publish(
        app,
        UpdateState {
            phase: "staged".into(),
            info: Some(info),
            downloaded: total,
            total,
            ..Default::default()
        },
    );
    Ok(())
}

/// 沿用插件的代理和认证头，Range 由续传层生成；压缩会破坏字节偏移，必须禁用。
fn build_sources(candidates: &[Update]) -> Result<Vec<transfer::Source>, DownloadFailure> {
    use reqwest::header::{ACCEPT, ACCEPT_ENCODING, HeaderValue, RANGE};
    candidates
        .iter()
        .map(|update| {
            let mut headers = update.headers.clone();
            headers
                .entry(ACCEPT)
                .or_insert(HeaderValue::from_static("application/octet-stream"));
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
            headers.remove(RANGE);
            let mut client = reqwest::Client::builder()
                .user_agent(concat!("TimerBox/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(180))
                // 竞速只在有可换的源时才救得了停住的连接；单源、或候选也挂了的时候，
                // 靠读超时让它 30 秒就失败换源，而不是等满 180 秒的总超时
                .read_timeout(Duration::from_secs(30));
            if update.no_proxy {
                client = client.no_proxy();
            } else if let Some(proxy) = &update.proxy {
                client = client.proxy(
                    reqwest::Proxy::all(proxy.as_str())
                        .map_err(|e| DownloadFailure::new(e.to_string(), "config"))?,
                );
            }
            let request = client
                .build()
                .map_err(|e| DownloadFailure::new(e.to_string(), "config"))?
                .get(update.download_url.clone())
                .headers(headers);
            Ok(transfer::Source {
                request,
                id: cache::package_id(&update.version, &update.signature),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_stops_pending_request_but_normal_request_completes() {
        CANCELLED.store(true, Ordering::SeqCst);
        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            cancellable(std::future::pending::<()>()),
        )
        .await;
        CANCELLED.store(false, Ordering::SeqCst);
        assert_eq!(
            outcome.expect("取消必须及时返回").unwrap_err().kind,
            "cancelled"
        );
        assert_eq!(cancellable(async { 42 }).await.unwrap(), 42);
    }

    /// 守卫：读超时是竞速的兜底 —— 单源、或候选也挂了的时候，靠它在 30 秒内失败换源。
    /// `build_sources` 要插件里的 `Update` 才能构造，单测里造不出来，所以盯源码
    /// （与 `sources` 里 `download_candidates_actually_applies_the_rank` 同一做法）。
    #[test]
    fn download_client_has_a_read_timeout() {
        let src = include_str!("download.rs");
        let body = src
            .split("fn build_sources(")
            .nth(1)
            .expect("build_sources 缺失")
            .split("\n}\n")
            .next()
            .expect("没找到 build_sources 的结尾");
        assert!(
            body.contains(".read_timeout("),
            "下载客户端必须设读超时，否则挂死的连接要等满 180 秒总超时"
        );
    }
}
