//! 多源竞速下载：一条主连接 + 一条有预算的候选连接。
//!
//! ## 结构
//!
//! 主连接负责真正把包下完并写续传缓存；候选连接只做一件事——**采样测速**，随时可弃。
//! 两者都在本函数所在的 future 里，谈不上「后台残留任务」：调用被取消（用户点取消、
//! 超时、升级政策变化）时整个 future 被 drop，两条连接一起关掉。这是刻意的设计，
//! 不留下脱离控制的后台下载。
//!
//! ## 为什么候选要「暂停」而不是「丢弃」
//!
//! 采样到字节上限后如果直接把候选丢掉，那它就白连了；等下次要比较时得重连、重付 TTFB。
//! 所以到上限后把连接**留住但停止读取**（`held` 暂存越界的那一小截），只有真要接管时
//! 才消费它。代价是占着一条 HTTP 连接，收益是决策可以延后到主连接明确变慢的那一刻。
//!
//! ## 公平轮询
//!
//! `tokio::select!` 默认随机挑选就绪分支。如果主连接一直有数据（就绪），预算定时器就
//! 可能永远排不上队，于是「主连接变慢」这件事永远不会被判定。所以定时器分支必须能与
//! 数据分支公平竞争 —— 这也是为什么预算记账放在 250ms tick 里而不是数据回调里。
//!
//! ## 停住比慢更糟
//!
//! 「慢」有两种：还在 trickle，和一个字节都不来了。前一种靠测速窗口发现；后一种窗口
//! 均值恰好是 0，反而会被「速率必须大于 0」挡在门外 —— 最糟的情况要等整条请求的总
//! 超时才换源（实测过：3.2MB 的包要等满 180 秒）。所以这里另外盯「多久没有新字节」：
//! 一个测速窗口内颗粒无收就当停住，允许候选接管；首字节之前同样算。
//! 实在换不了源时，由客户端的读超时兜底（见 `download::build_sources`）。

use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;

use super::cache::PackageDownloadError;
use super::race_policy::{Meter, Policy, worth_switching};
use super::transfer::{Source, Transfer, open_partial};

/// 候选连接的两种阶段：还在建连，或已在流式传输。
enum Trial<'a> {
    Opening(BoxFuture<'a, Result<Transfer, PackageDownloadError>>),
    Streaming(Box<Transfer>),
}

enum TrialEvent {
    Open(Result<Box<Transfer>, PackageDownloadError>),
    Chunk(Result<Option<Vec<u8>>, PackageDownloadError>),
}

/// 把候选的两种阶段统一成一个 future，`select!` 里只需写一条分支。
async fn trial_event(trial: &mut Option<Trial<'_>>) -> TrialEvent {
    match trial {
        Some(Trial::Opening(future)) => TrialEvent::Open(future.await.map(Box::new)),
        Some(Trial::Streaming(transfer)) => TrialEvent::Chunk(transfer.next().await),
        // 没有候选时永远不就绪：这个分支挂着，不会抢走主连接的轮询机会
        None => std::future::pending().await,
    }
}

/// 候选此刻还该不该继续读。
///
/// 两个上限任一到达就停：单次 `probe_bytes`、总 `total_bytes`。已暂停（有 `held`）的自然
/// 不再读。这不是「关掉连接」，只是不再从它读数据。
fn trial_readable(trial: &Option<Trial<'_>>, policy: Policy, used: u64) -> bool {
    match trial {
        Some(Trial::Opening(_)) => true,
        Some(Trial::Streaming(transfer)) => {
            transfer.held.is_none()
                && transfer.received < policy.probe_bytes
                && used < policy.total_bytes
        }
        None => false,
    }
}

/// 当前瞬时速度。用「首字节到现在的字节数」而不是窗口平均 —— 候选只活几秒，没有窗口。
fn rate(transfer: &Transfer) -> f64 {
    transfer
        .first_byte
        .map(|start| {
            transfer.received as f64
                / transfer
                    .sample_end
                    .unwrap_or_else(Instant::now)
                    .saturating_duration_since(start)
                    .as_secs_f64()
                    .max(0.001)
        })
        .unwrap_or(0.0)
}

/// 只有连接层/超时/传输中断值得原地重试一次；签名错、包太大、范围错重试无意义。
fn retryable(error: &PackageDownloadError) -> bool {
    error.retryable()
}

/// 从多个等价源下载同一个包，返回「用了第几个源」和验签通过的字节。
///
/// `size_hint` 只是握手前的猜测；第一条连接拿到 `Content-Length` 后会用真实大小重算
/// 全部预算。这样调用方不必先发一次请求探大小，也不会因为「事先不知道」就退化成
/// 最小预算（那会让 3.2MB 的包按 1MB 的窗口测速，来不及判定就下完了）。
///
/// `verify` 在**每个**源下完后都调一次：某个镜像同步出旧包、或中间人被劫持，都只能靠
/// 验签发现。验签失败的字节绝不能拿去安装，也不能污染后续源的续传缓存。
pub async fn download<V, F>(
    sources: &[Source],
    path: &Path,
    size_hint: Option<u64>,
    mut progress: impl FnMut(usize, usize, Option<u64>, f64),
    verify: V,
) -> Result<(usize, Vec<u8>), PackageDownloadError>
where
    V: Fn(usize, Vec<u8>) -> F,
    F: Future<Output = Result<Vec<u8>, PackageDownloadError>>,
{
    if sources.is_empty() {
        return Err(PackageDownloadError::InvalidRange);
    }
    let mut policy = Policy::for_package(size_hint);
    let mut attempts = vec![0u8; sources.len()];
    let mut challenged = vec![false; sources.len()];
    let mut failed = vec![false; sources.len()];
    let mut index = 0usize;
    // 候选总共花掉的时间和字节：超了就停止再开候选
    let mut budget_time = Duration::ZERO;
    let mut budget_bytes = 0u64;
    let mut last_error = PackageDownloadError::InvalidRange;

    while index < sources.len() {
        attempts[index] += 1;
        let source = &sources[index];

        // 续传缓存打不开就退化成纯内存下载：丢续传能力，但不该因此整个失败
        let (file, prefix) = match open_partial(path, &source.id).await {
            Ok((file, prefix)) => (Some(file), prefix),
            Err(error) => {
                log::warn!("[Update] 续传缓存不可用，改用内存下载: {error}");
                (None, Vec::new())
            }
        };

        let opened = Transfer::open(source, prefix, file).await;
        if let Ok(mut primary) = opened {
            // 现在知道真实包大小了，按它重算预算。只在第一次真实得知时算——
            // 后续切源时 total 已经一致（`worth_switching` 会拦住长度不同的源）。
            if let Some(total) = primary.total
                && total != 0
            {
                policy = Policy::for_package(Some(total));
            }

            let mut trial: Option<Trial<'_>> = None;
            let mut trial_index = 0usize;
            let mut trial_start = Instant::now();
            let mut meter = Meter::default();
            let mut primary_rate = 0.0f64;
            let mut tick = tokio::time::interval(Duration::from_millis(250));
            // 主连接一直有数据时不能让 tick 追赶式连发，否则预算会瞬间耗光
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            progress(index, primary.bytes.len(), primary.total, 0.0);

            loop {
                tokio::select! {
                    result = primary.next() => {
                        match result {
                            Ok(Some(chunk)) => {
                                if let Err(error) = primary.record(&chunk).await {
                                    last_error = error;
                                    break;
                                }
                            }
                            Ok(None) => {
                                // 传输结束：先查长度是否等于声明值
                                if let Err(error) = primary.finish() {
                                    last_error = error;
                                    break;
                                }
                                let bytes = std::mem::take(&mut primary.bytes);
                                match verify(index, bytes).await {
                                    Ok(bytes) => return Ok((index, bytes)),
                                    Err(error) => {
                                        last_error = error;
                                        // 错误签名的续传缓存绝不能留给下一个源
                                        drop(primary);
                                        let _ = tokio::fs::remove_file(path).await;
                                        break;
                                    }
                                }
                            }
                            Err(error) => {
                                last_error = error;
                                break;
                            }
                        }
                    }
                    event = trial_event(&mut trial), if trial_readable(&trial, policy, budget_bytes) => {
                        let mut discard = false;
                        let mut completed = false;
                        match event {
                            TrialEvent::Open(Ok(transfer)) => trial = Some(Trial::Streaming(transfer)),
                            TrialEvent::Open(Err(_)) => discard = true,
                            TrialEvent::Chunk(Ok(Some(chunk))) => {
                                if let Some(Trial::Streaming(transfer)) = trial.as_mut() {
                                    let remaining = policy
                                        .probe_bytes
                                        .saturating_sub(transfer.received)
                                        .min(policy.total_bytes.saturating_sub(budget_bytes));
                                    // 只读到上限为止，超出的一小截暂存起来（见模块注释）
                                    let take = chunk.len().min(remaining as usize);
                                    budget_bytes += take as u64;
                                    if transfer.record(&chunk[..take]).await.is_err() {
                                        discard = true;
                                    }
                                    if take < chunk.len() {
                                        transfer.held = Some(chunk[take..].to_vec());
                                    }
                                    if transfer.received >= policy.probe_bytes
                                        || budget_bytes >= policy.total_bytes
                                    {
                                        // 是我们主动停的读，不能算成网络变慢
                                        transfer.sample_end = Some(Instant::now());
                                    }
                                }
                            }
                            TrialEvent::Chunk(Ok(None)) => completed = true,
                            TrialEvent::Chunk(Err(_)) => discard = true,
                        }
                        if completed {
                            // 候选自己先下完了：它比主连接快，且字节完整
                            if let Some(Trial::Streaming(mut transfer)) = trial.take()
                                && transfer.finish().is_ok()
                            {
                                let bytes = std::mem::take(&mut transfer.bytes);
                                // 快速但损坏的候选不能顶替仍健康的主连接
                                if let Ok(bytes) = verify(trial_index, bytes).await {
                                    return Ok((trial_index, bytes));
                                }
                            }
                            discard = true;
                        }
                        if discard {
                            budget_time += trial_start.elapsed();
                            trial = None;
                        }
                    }
                    _ = tick.tick() => {
                        let now = Instant::now();
                        if primary.first_byte.is_some()
                            && let Some(speed) = meter.observe(now, primary.received, policy.window)
                        {
                            primary_rate = speed;
                        }
                        progress(index, primary.bytes.len(), primary.total, rate(&primary));

                        // ---- 完全停住也算慢 ----
                        // 一个测速窗口内没有任何新字节（首字节之前同样算）。只认「慢但在动」
                        // 会漏掉最糟的情况：连接挂着不动，只能等整条请求的总超时。
                        let stopped = primary.idle_for(now) >= policy.stall_after();
                        // 停住时窗口均值里可能还残留着停住之前的字节，显式按 0 交给接管判定
                        let primary_effective = if stopped { 0.0 } else { primary_rate };

                        // ---- 有候选在跑：判断要不要接管 ----
                        if let Some(Trial::Streaming(candidate)) = trial.as_ref() {
                            let sampled = candidate
                                .first_byte
                                .is_some_and(|start| start.elapsed() >= policy.sample);
                            // 直接用实测速率。**不要**再拿 `received / sample` 去封顶：
                            // 那会把「64ms 收到 108KB」的 1.69MB/s 压成 108KB/s，
                            // 于是快源被算成慢源、永不接管（实测踩过）。
                            // 噪声风险由 `sampled`（已过 wall clock 采样期）和
                            // `worth_switching` 的 ETA 门槛共同挡住。
                            let candidate_rate = rate(candidate);
                            if sampled
                                && trial_start.elapsed() < policy.probe_time
                                && budget_time + trial_start.elapsed() < policy.total_time
                                && worth_switching(
                                    (primary.bytes.len(), primary.total, primary_effective),
                                    (candidate.bytes.len(), candidate.total, candidate_rate),
                                    policy.min_saving,
                                )
                            {
                                let Some(Trial::Streaming(mut winner)) = trial.take() else {
                                    unreachable!("上面已确认是 Streaming")
                                };
                                budget_time += trial_start.elapsed();
                                log::warn!(
                                    "[Update] 候选源 {} 的剩余耗时明显更低，接管当前源 {}",
                                    trial_index + 1,
                                    index + 1
                                );
                                // 先放掉旧连接与文件句柄，Windows 上才能重新打开同名文件
                                drop(primary);
                                winner.persist(path, &sources[trial_index].id).await;
                                // 接管后重新观测：采样期被停读的那段时间不能带进主连接速度
                                winner.first_byte = None;
                                winner.sample_end = None;
                                winner.received = 0;
                                winner.last_byte = None;
                                winner.opened_at = now;
                                primary = *winner;
                                index = trial_index;
                                // 不再挑战回旧主源：它刚被判定为慢
                                attempts[index] = 1;
                                meter = Meter::default();
                                primary_rate = 0.0;
                                progress(index, primary.bytes.len(), primary.total, 0.0);
                            }
                        }

                        // ---- 候选到期或被停读：释放 ----
                        let expired = trial.as_ref().is_some_and(|_| {
                            trial_start.elapsed() >= policy.probe_time
                                || budget_time + trial_start.elapsed() >= policy.total_time
                                || matches!(
                                    trial,
                                    Some(Trial::Streaming(ref t))
                                        if t.first_byte.is_some_and(|s| s.elapsed() >= policy.sample)
                                            && (t.received >= policy.probe_bytes
                                                || budget_bytes >= policy.total_bytes)
                                )
                        });
                        if expired {
                            budget_time += trial_start.elapsed();
                            trial = None;
                        }

                        // ---- 主连接慢（或已经停住），开候选 ----
                        let stalled = trial.is_none()
                            && (stopped
                                || (primary_rate > 0.0 && primary_rate < policy.slow_rate))
                            && budget_time < policy.total_time
                            && budget_bytes < policy.total_bytes
                            && primary.total.is_none_or(|t| (primary.bytes.len() as u64) < t);
                        if stalled && policy.worth_racing() {
                            // 每个源最多被挑战一次，避免在几个慢源之间来回切
                            if let Some(next) = sources.iter().enumerate().position(|(i, item)| {
                                attempts[i] == 0 && !challenged[i] && item.id == sources[index].id
                            }) {
                                challenged[next] = true;
                                trial_index = next;
                                trial_start = Instant::now();
                                // 候选带主连接的已有进度，这样比较的是「剩余耗时」而非从头速度
                                let prefix = primary.bytes.clone();
                                trial = Some(Trial::Opening(Box::pin(Transfer::open(
                                    &sources[next],
                                    prefix,
                                    None,
                                ))));
                            }
                        }
                    }
                }
            }
            // 离开作用域时主连接与候选一起 drop：不留下脱离取消控制的后台下载
        } else if let Err(error) = opened {
            last_error = error;
        }

        log::warn!(
            "[Update] 源 {} 下载或验签失败，尝试其余源: {last_error}",
            index + 1
        );
        failed[index] = true;
        if let Some(next) = attempts.iter().position(|&count| count == 0) {
            // 有没试过的源，优先试
            index = next;
        } else if let Some(next) = failed.iter().position(|&bad| !bad) {
            // 接管后候选若失败，允许回退到先前健康的主源（这不是来回切）
            index = next;
        } else if attempts[index] < 2 && retryable(&last_error) {
            // 连接类错误原地重试一次
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else {
            break;
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只有连接/超时/传输中断值得重试；验签失败、包太大重试多少次都一样。
    #[test]
    fn only_transient_errors_are_retried() {
        assert!(!retryable(&PackageDownloadError::InvalidRange));
        assert!(!retryable(&PackageDownloadError::TooLarge));
        assert!(!retryable(&PackageDownloadError::Verify("bad".into())));
        assert!(!retryable(&PackageDownloadError::Network {
            message: "disk full".into(),
            retryable: false
        }));
        assert!(retryable(&PackageDownloadError::Network {
            message: "connection reset".into(),
            retryable: true
        }));
    }
}
