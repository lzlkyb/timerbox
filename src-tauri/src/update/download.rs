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
pub(super) async fn cancellable<T>(
    future: impl std::future::Future<Output = T>,
    version: Option<&str>,
) -> Result<T, DownloadFailure> {
    tokio::select! {
        result = future => Ok(result),
        _ = async {
            loop {
                // 即使策略轮询延后，跨过宽限期的下载也要停止。
                if CANCELLED.load(Ordering::SeqCst) || version.is_some_and(|v| !eligible(v)) { break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } => Err(DownloadFailure::new("下载已取消", "cancelled")),
    }
}

pub(super) async fn run(
    app: &AppHandle,
    updates: Vec<Update>,
    custom: bool,
) -> Result<(), DownloadFailure> {
    let dir = data_dir(app);
    let candidates = sources::download_candidates(updates, custom);
    let race_sources = build_sources(&candidates)?;
    let partial = cache::partial_path(&dir);
    let mut last_emit = std::time::Instant::now();
    let mut current_source = 0;
    let outcome = cancellable(
        race::download(
            &race_sources,
            &partial,
            None,
            |index, downloaded, total, speed| {
                let session = lock_session();
                if !session.active() || CANCELLED.load(Ordering::SeqCst) {
                    return;
                }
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
                    if !begin_verify(app, &update, bytes.len()) {
                        return Err(PackageDownloadError::Verify("版本已失效".into()));
                    }
                    let result = tokio::task::spawn_blocking(move || {
                        update
                            .verify(&bytes)
                            .map_err(|e| PackageDownloadError::Verify(e.to_string()))?;
                        Ok(bytes)
                    })
                    .await
                    .map_err(|e| PackageDownloadError::Network {
                        message: e.to_string(),
                        retryable: false,
                    })?;
                    // 主源验签失败后可能要等下一条连接，不能在等待期间继续显示验签中。
                    if result.is_err() {
                        let session = lock_session();
                        if session.active() && !CANCELLED.load(Ordering::SeqCst) {
                            publish(
                                app,
                                UpdateState {
                                    phase: "downloading".into(),
                                    info: session.latest.clone(),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                    result
                }
            },
        ),
        Some(&candidates[0].version),
    )
    .await?;
    let (index, bytes) = outcome.map_err(|error| {
        let message = match error.kind() {
            "signature" => "更新包签名校验失败，请重新下载",
            "package_size" => "更新包超过大小上限",
            "timeout" => "下载超时，请继续下载",
            _ => "下载中断，请重试",
        };
        DownloadFailure::new(message, error.kind())
    })?;

    let update = candidates[index].clone();
    if CANCELLED.load(Ordering::SeqCst) || !lock_session().active() {
        return Err(DownloadFailure::new("下载已取消", "cancelled"));
    }
    let path = cache::package_path(&dir);
    let save_path = path.clone();
    // 等待写盘完成后再判定一次，避免取消 future 之后阻塞线程把旧包写回来。
    let staged = tokio::task::spawn_blocking(move || {
        if cache::persist_package(&save_path, &update.version, &update.signature, &bytes)
            .and_then(|()| cache::save_metadata(&save_path, &update))
            .is_err()
        {
            cache::clear_package(&save_path);
            log::warn!("[Update] 更新包缓存失败，仍可从内存安装");
        }
        StagedUpdate { update, bytes }
    })
    .await
    .map_err(|_| DownloadFailure::new("保存更新包失败", "cache"))?;
    let mut session = lock_session();
    if !session.active() || CANCELLED.load(Ordering::SeqCst) {
        cache::clear_package(&path);
        return Err(DownloadFailure::new("下载已取消", "cancelled"));
    }
    let _ = std::fs::remove_file(&partial);
    stage(app, &mut session, staged, false, false);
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
                        .map_err(|_| DownloadFailure::new("更新下载配置有误", "config"))?,
                );
            }
            let request = client
                .build()
                .map_err(|_| DownloadFailure::new("更新下载配置有误", "config"))?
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
            cancellable(std::future::pending::<()>(), None),
        )
        .await;
        CANCELLED.store(false, Ordering::SeqCst);
        assert_eq!(
            outcome.expect("取消必须及时返回").unwrap_err().kind,
            "cancelled"
        );
        assert_eq!(cancellable(async { 42 }, None).await.unwrap(), 42);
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
