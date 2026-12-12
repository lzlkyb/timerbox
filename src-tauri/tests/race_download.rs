//! 竞速与续传的集成测试：起真实 TCP 服务器，走真实的 reqwest + tokio fs。
//!
//! ## 为什么不能只靠单测
//!
//! 单测只能钉住纯函数（`worth_switching`、`resumed_size`）。但竞速真正的失败模式在
//! **时序**上：
//!
//! - 候选连接被 `select!` 取消时，`.part` 文件会不会留下半次写导致偏移错乱？
//! - 切源之后，新连接是不是真的从「已下载字节」处续传，而不是从头再来？
//! - 慢源被判定为慢之后，事件循环会不会被主连接的数据流饿死，永远不判定？
//! - 服务端忽略 `Range` 返回 200 时，客户端是不是真的清空前缀（否则包会翻倍）？
//!
//! 这些都必须跑起来看。所以这里起真服务器、写真文件，用真实字节数断言。
//!
//! ## 假服务器的可控性
//!
//! 每个端点可以独立配置：速率（每 chunk 之间 sleep）、是否支持 Range、是否故意返回
//! 错误的 Content-Range。这样能在一条测试里复现「慢源 + 忽略 Range 的源 + 正确的源」。

#![cfg(test)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use timerbox_lib::update::cache::PackageDownloadError;
use timerbox_lib::update::race;
use timerbox_lib::update::transfer::Source;

/// 端点行为。每个测试按需要组合。
#[derive(Clone, Copy, Debug)]
struct Behavior {
    /// 每个 chunk 之后等这么久（0 = 全速）
    delay: Duration,
    /// 每次写多少字节
    chunk: usize,
    /// 是否理睬 `Range: bytes=N-`
    honor_range: bool,
    /// 故意把 Content-Range 的起点写错（模拟镜像的 bug）
    break_range: bool,
    /// 发完这么多字节就挂住：不关连接，也不再发（模拟代理把连接吊死）
    stall_after: Option<usize>,
}

impl Behavior {
    fn fast() -> Self {
        Self {
            delay: Duration::ZERO,
            chunk: 64 * 1024,
            honor_range: true,
            break_range: false,
            stall_after: None,
        }
    }
    fn slow(delay_ms: u64) -> Self {
        Self {
            delay: Duration::from_millis(delay_ms),
            chunk: 8 * 1024,
            honor_range: true,
            break_range: false,
            stall_after: None,
        }
    }
    /// 发 `bytes` 个字节后挂住。`0` 表示连响应头之外的第一个字节都不发。
    fn stall(bytes: usize) -> Self {
        Self {
            stall_after: Some(bytes),
            ..Self::fast()
        }
    }
    fn ignores_range() -> Self {
        Self {
            honor_range: false,
            ..Self::fast()
        }
    }
    fn broken_range() -> Self {
        Self {
            break_range: true,
            ..Self::fast()
        }
    }
}

/// 起一个假服务器，返回地址、命中计数、请求偏移记录。
async fn serve(body: Vec<u8>, behavior: Behavior) -> (SocketAddr, Arc<AtomicU64>, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicU64::new(0));
    // 记录客户端请求的 Range 起点，用来断言「切源后是续传而不是从头下」
    let last_offset = Arc::new(AtomicU64::new(u64::MAX));
    let body = Arc::new(body);
    let hits_task = Arc::clone(&hits);
    let offset_task = Arc::clone(&last_offset);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let body = Arc::clone(&body);
            let hits = Arc::clone(&hits_task);
            let last_offset = Arc::clone(&offset_task);
            tokio::spawn(async move {
                hits.fetch_add(1, Ordering::SeqCst);
                // 读请求头（只要够判断 Range 就行）
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let offset = head
                    .lines()
                    .find_map(|l| {
                        let l = l.trim();
                        let v = l
                            .strip_prefix("range:")
                            .or_else(|| l.strip_prefix("Range:"))?;
                        let v = v.trim().strip_prefix("bytes=")?;
                        v.split('-').next()?.trim().parse::<u64>().ok()
                    })
                    .unwrap_or(0);
                let has_range = offset > 0 && behavior.honor_range;
                if offset > 0 {
                    last_offset.store(offset, Ordering::SeqCst);
                }

                let total = body.len();
                let start = if has_range { offset as usize } else { 0 };
                let headers = if has_range {
                    // break_range: 起点故意写成 0，模拟「镜像把 Range 当摆设」
                    let reported = if behavior.break_range { 0 } else { offset };
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                        total - start,
                        reported,
                        total - 1,
                        total
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                    )
                };
                if socket.write_all(headers.as_bytes()).await.is_err() {
                    return;
                }
                let mut at = start;
                // stall_after：只发到指定位置。续传请求从更靠后的位置开始时，
                // 起点已经在挂住点之后，就一个字节都不发
                let limit = behavior
                    .stall_after
                    .map_or(total, |stop| stop.max(start).min(total));
                while at < limit {
                    let end = (at + behavior.chunk).min(limit);
                    if socket.write_all(&body[at..end]).await.is_err() {
                        return;
                    }
                    let _ = socket.flush().await;
                    at = end;
                    if !behavior.delay.is_zero() {
                        tokio::time::sleep(behavior.delay).await;
                    }
                }
                if limit < total {
                    // 挂住：不关连接也不再发，直到客户端放弃
                    std::future::pending::<()>().await;
                }
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, hits, last_offset)
}

/// 构造一个指向 `addr` 的 `Source`。id 用固定值，测试里不关心包身份。
fn source(addr: SocketAddr, id_byte: u8) -> Source {
    let client = reqwest::Client::builder()
        .user_agent("timerbox-test")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap();
    Source {
        request: client.get(format!("http://{addr}/pkg.bin")),
        id: [id_byte; 32],
    }
}

/// 同 [`source`]，但带读超时：生产里的下载客户端就有，用来钉住
/// 「挂死的连接不会一直拖到总超时」。总超时仍然是 60 秒。
fn source_read_timeout(addr: SocketAddr, id_byte: u8, read_timeout: Duration) -> Source {
    let client = reqwest::Client::builder()
        .user_agent("timerbox-test")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .read_timeout(read_timeout)
        .build()
        .unwrap();
    Source {
        request: client.get(format!("http://{addr}/pkg.bin")),
        id: [id_byte; 32],
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox-race-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 测试用的包体：大小足够跨多个 chunk，且内容可校验。
fn payload(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

/// 测试里的「验签」：比对字节是否与期望一致。等价于生产里的 minisign 校验。
fn expect_bytes(
    expected: Vec<u8>,
) -> impl Fn(usize, Vec<u8>) -> std::future::Ready<Result<Vec<u8>, PackageDownloadError>> {
    move |_index, bytes| {
        let ok = bytes == expected;
        std::future::ready(if ok {
            Ok(bytes)
        } else {
            Err(PackageDownloadError::Verify("字节不匹配".into()))
        })
    }
}

// ============ 1. 单源正常下载 ============

#[tokio::test]
async fn downloads_from_a_single_fast_source() {
    let body = payload(600 * 1024);
    let (addr, _hits, _) = serve(body.clone(), Behavior::fast()).await;
    let dir = temp_dir("single");

    let (index, bytes) = race::download(
        &[source(addr, 1)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await
    .expect("单源应成功");

    assert_eq!(index, 0);
    assert_eq!(bytes.len(), body.len());
    assert_eq!(bytes, body, "内容必须逐字节一致");
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 2. 慢源切到快源 ============

#[tokio::test]
async fn switches_from_slow_source_to_fast_one() {
    // 必须是「值得竞速」的包：小于 1MB 时 Policy 会主动跳过探测（那是正确行为），
    // 这里要测的是竞速本身，所以用接近真实安装包的 3MB。
    let body = payload(3 * 1024 * 1024);
    // 慢源：每 8KB 等 40ms → 约 200KB/s，下完 3MB 要 ~15s
    let (slow_addr, slow_hits, _) = serve(body.clone(), Behavior::slow(40)).await;
    // 快源：全速
    let (fast_addr, fast_hits, _) = serve(body.clone(), Behavior::fast()).await;
    let dir = temp_dir("switch");

    let started = Instant::now();
    let result = race::download(
        &[source(slow_addr, 1), source(fast_addr, 1)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await;
    let elapsed = started.elapsed();

    let (index, bytes) = result.expect("应切到快源并完成");
    assert_eq!(bytes, body, "内容必须正确");
    assert_eq!(index, 1, "应由第 2 个（快）源完成");
    assert!(fast_hits.load(Ordering::SeqCst) >= 1, "快源必须真的被连过");
    assert!(slow_hits.load(Ordering::SeqCst) >= 1, "慢源应被先试过");
    // 慢源独占需要 ~15s；切源后应在数秒内完成。给足容差避免 CI 抖动误判。
    assert!(
        elapsed < Duration::from_secs(10),
        "切源没生效，耗时 {elapsed:?}（慢源独占约需 15s）"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 3. 切源后是续传，不是从头下 ============

#[tokio::test]
async fn after_switch_the_new_source_resumes_at_offset() {
    let body = payload(3 * 1024 * 1024);
    let (slow_addr, _, _) = serve(body.clone(), Behavior::slow(30)).await;
    let (fast_addr, _, fast_offset) = serve(body.clone(), Behavior::fast()).await;
    let dir = temp_dir("resume");

    let (index, bytes) = race::download(
        &[source(slow_addr, 1), source(fast_addr, 1)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await
    .expect("应成功");

    assert_eq!(
        bytes, body,
        "续传拼出来的包必须逐字节正确（这是最容易静默出错的地方）"
    );
    if index == 1 {
        let offset = fast_offset.load(Ordering::SeqCst);
        assert!(
            offset > 0 && offset != u64::MAX,
            "切到快源时必须带 Range 续传，实际请求偏移 {offset}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 4. 忽略 Range 的源不能污染包 ============

#[tokio::test]
async fn source_ignoring_range_is_handled_without_double_length() {
    // 这是最危险的形态：客户端请求 `bytes=N-`，服务端回 200 整包。
    // 若客户端把响应追加到已有 N 字节后面，包会变成 N+total 长 —— 长度对不上签名，
    // 而且如果验签被当成「网络抖动」重试，就永远修不好。
    let body = payload(500 * 1024);
    let (addr, _, _) = serve(body.clone(), Behavior::ignores_range()).await;
    let dir = temp_dir("ignore-range");

    let (_index, bytes) = race::download(
        &[source(addr, 7)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await
    .expect("忽略 Range 的源也应能下完");

    assert_eq!(bytes.len(), body.len(), "长度不能翻倍");
    assert_eq!(bytes, body);
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 5. 错误 Content-Range 必须被拒 ============

#[tokio::test]
async fn broken_content_range_is_rejected_then_recovered_from_other_source() {
    let body = payload(700 * 1024);
    // 坏源：声称支持 Range 但起点永远写 0。
    //
    // 注意：这种坏只在**续传请求**（offset > 0）时才暴露。从 0 开始的首个请求
    // 服务端回的是普通 200，一切正常。所以必须预置一个合法 .part，
    // 让客户端真的发 Range: bytes=N-，否则测的是另一条路径。
    let (broken_addr, _, _) = serve(body.clone(), Behavior::broken_range()).await;
    let (good_addr, _, _) = serve(body.clone(), Behavior::fast()).await;
    let dir = temp_dir("broken-range");
    let partial = dir.join("p.part");

    // 预置 200KB 合法续传前缀（32 字节 id + 数据），id 与服务端源一致
    let mut prefix = vec![1u8; 32];
    prefix.extend_from_slice(&body[..200 * 1024]);
    std::fs::write(&partial, &prefix).unwrap();

    let (index, bytes) = race::download(
        &[source(broken_addr, 1), source(good_addr, 1)],
        &partial,
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await
    .expect("坏源应被跳过，由好源完成");

    assert_eq!(bytes.len(), body.len(), "长度必须正确，不能被错 Range 拼坏");
    assert_eq!(bytes, body);
    assert_eq!(
        index,
        1,
        "错 Content-Range 必须被拒，由健康源接手（实际由第 {} 个源完成）",
        index + 1
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn verify_failure_falls_through_and_clears_partial() {
    let good = payload(400 * 1024);
    // 必须真的不同：payload() 是确定性的，直接再调一次得到同一份字节，
    // 那样「坏源」根本不会验签失败（这个错误我写过一次，会让测试假装通过）
    let mut bad = payload(400 * 1024);
    bad[1000] ^= 0xFF;
    // 第 1 个源给的是「内容不对」的字节（长度一样，内容不同）
    let (bad_addr, _, _) = serve(bad.clone(), Behavior::fast()).await;
    let (good_addr, _, _) = serve(good.clone(), Behavior::fast()).await;
    let dir = temp_dir("verify-fail");
    let partial = dir.join("p.part");

    let (index, bytes) = race::download(
        &[source(bad_addr, 1), source(good_addr, 1)],
        &partial,
        Some(good.len() as u64),
        |_, _, _, _| {},
        expect_bytes(good.clone()),
    )
    .await
    .expect("坏源验签失败后应换源成功");

    assert_eq!(index, 1);
    assert_eq!(bytes, good);
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 7. 全部源失败要返回错误，不能挂住 ============

#[tokio::test]
async fn all_sources_failing_returns_error_promptly() {
    let body = payload(300 * 1024);
    // 起一个立刻返回 500 的服务器
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                let _ = socket.shutdown().await;
            });
        }
    });
    let dir = temp_dir("all-fail");

    let started = Instant::now();
    let result = race::download(
        &[source(addr, 8)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body),
    )
    .await;
    let elapsed = started.elapsed();

    assert!(result.is_err(), "全失败必须返回 Err");
    assert!(
        elapsed < Duration::from_secs(20),
        "失败路径不能长时间挂住，耗时 {elapsed:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 8. 断点续传跨调用复用 .part ============

#[tokio::test]
async fn partial_file_is_reused_across_download_calls() {
    // 第一次：只给前面一小段就断掉（用极短超时模拟中断），留下 .part
    let body = payload(1500 * 1024);
    let (addr, _, _) = serve(body.clone(), Behavior::slow(20)).await;
    let dir = temp_dir("reuse");
    let partial = dir.join("p.part");

    // 用 1.2 秒超时打断第一次下载
    let interrupted = tokio::time::timeout(
        Duration::from_millis(1200),
        race::download(
            &[source(addr, 9)],
            &partial,
            Some(body.len() as u64),
            |_, _, _, _| {},
            expect_bytes(body.clone()),
        ),
    )
    .await;
    assert!(interrupted.is_err(), "应当被超时打断");

    // .part 必须存在且有内容（32 字节 id + 已下载字节）
    let leftover = std::fs::metadata(&partial)
        .expect("中断后应留下续传缓存")
        .len();
    assert!(
        leftover > 32,
        "续传缓存里应有实际数据，实际 {leftover} 字节"
    );

    // 第二次：同一 id 应从断点继续，最终仍要逐字节正确
    let (fast_addr, _, resume_offset) = serve(body.clone(), Behavior::fast()).await;
    let (_, bytes) = race::download(
        &[source(fast_addr, 9)],
        &partial,
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await
    .expect("第二次应完成");

    assert_eq!(bytes, body, "续传拼接后必须逐字节正确");
    let offset = resume_offset.load(Ordering::SeqCst);
    // 🔴 这里曾经写成 `offset > 0`，而没带 Range 时计数器保持初始值 `u64::MAX`，
    // 于是一个不续传的实现也能通过 —— 典型的假绿。必须是「既不是哨兵值、也大于 0、
    // 而且确实小于总长」三段。
    assert_ne!(
        offset,
        u64::MAX,
        "第二次请求没有带 Range（计数器仍是哨兵值）"
    );
    assert!(offset > 0, "断点偏移必须大于 0，实际 {offset}");
    assert!(
        offset < body.len() as u64,
        "断点偏移不能等于总长，实际 {offset} / {}",
        body.len()
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 9. 续传缓存的 id 不匹配要重下 ============

#[tokio::test]
async fn stale_partial_with_other_id_is_discarded() {
    let body = payload(400 * 1024);
    let dir = temp_dir("stale-id");
    let partial = dir.join("p.part");
    // 预置一个 id 为 0xAA 的续传文件（内容是垃圾）
    let mut stale = vec![0xAAu8; 32];
    stale.extend_from_slice(b"garbage-that-is-not-the-package");
    std::fs::write(&partial, &stale).unwrap();

    let (addr, _, first_offset) = serve(body.clone(), Behavior::fast()).await;
    let (_, bytes) = race::download(
        &[source(addr, 0xBB)],
        &partial,
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await
    .expect("应成功");

    assert_eq!(bytes, body, "不能把旧 id 的内容拼进来");
    // 哨兵值语义：只有 offset > 0 才会写计数器，所以 u64::MAX 表示「从未带过 Range」
    assert_eq!(
        first_offset.load(Ordering::SeqCst),
        u64::MAX,
        "id 不匹配时必须从 0 开始（不能带 Range），实际带了偏移"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 10. 超大包被拒 ============

#[tokio::test]
async fn oversized_package_is_rejected_before_downloading_everything() {
    // 声明一个 200MB 的包（超过 128MB 上限）。不能真的传完才发现。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sent = Arc::new(AtomicU64::new(0));
    let sent_task = Arc::clone(&sent);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let sent = Arc::clone(&sent_task);
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let total = 200u64 * 1024 * 1024;
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await;
                // 只发一点，确认客户端是靠 Content-Length 就把它拦掉了
                let chunk = vec![0u8; 64 * 1024];
                for _ in 0..4 {
                    if socket.write_all(&chunk).await.is_err() {
                        return;
                    }
                    sent.fetch_add(chunk.len() as u64, Ordering::SeqCst);
                }
                let _ = socket.shutdown().await;
            });
        }
    });
    let dir = temp_dir("oversize");

    let result = race::download(
        &[source(addr, 12)],
        &dir.join("p.part"),
        None,
        |_, _, _, _| {},
        |_, bytes| std::future::ready(Ok(bytes)),
    )
    .await;

    assert!(result.is_err(), "超大包必须被拒");
    let sent = sent.load(Ordering::SeqCst);
    assert!(
        sent < 1024 * 1024,
        "应在读 Content-Length 后立刻拒绝，实际已经收了 {sent} 字节"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 11. 主连接停住（首字节之前）要被候选接管 ============
//
// 这三条是实测踩出来的：竞速原来只认「慢但在动」。完全停住的连接窗口均值恰好是 0，
// 反而被「速率必须大于 0」挡在门外，只能等整条请求的总超时才换源。
// 这里客户端的总超时都是 60 秒，所以能及时返回只可能是修好了。

#[tokio::test]
async fn stalled_primary_before_first_byte_is_replaced_by_racing() {
    let body = payload(3 * 1024 * 1024);
    // 只发响应头，一个包体字节都不来
    let (stalled_addr, _, _) = serve(body.clone(), Behavior::stall(0)).await;
    let (fast_addr, fast_hits, _) = serve(body.clone(), Behavior::fast()).await;
    let dir = temp_dir("stall-head");

    let started = Instant::now();
    let result = race::download(
        &[source(stalled_addr, 1), source(fast_addr, 1)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await;
    let elapsed = started.elapsed();

    let (index, bytes) = result.expect("停住的源应被换掉");
    assert_eq!(bytes, body, "内容必须正确");
    assert_eq!(index, 1, "应由第 2 个（快）源完成");
    assert!(fast_hits.load(Ordering::SeqCst) >= 1, "快源必须真的被连过");
    // 3MB 的包：测速窗口约 2.3 秒、候选采样期约 0.9 秒
    assert!(
        elapsed < Duration::from_secs(15),
        "主连接停住后没有及时换源，耗时 {elapsed:?}（总超时是 60 秒）"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 12. 主连接停住（首块之后）同样要被接管 ============

#[tokio::test]
async fn stalled_primary_after_first_chunk_is_replaced_by_racing() {
    let body = payload(3 * 1024 * 1024);
    // 发 64KB 后挂住。这时窗口均值是 0，接管判定必须认「停住」而不是拒绝 0 速率
    let (stalled_addr, _, _) = serve(body.clone(), Behavior::stall(64 * 1024)).await;
    let (fast_addr, _, fast_offset) = serve(body.clone(), Behavior::fast()).await;
    let dir = temp_dir("stall-body");

    let started = Instant::now();
    let result = race::download(
        &[source(stalled_addr, 1), source(fast_addr, 1)],
        &dir.join("p.part"),
        Some(body.len() as u64),
        |_, _, _, _| {},
        expect_bytes(body.clone()),
    )
    .await;
    let elapsed = started.elapsed();

    let (index, bytes) = result.expect("停住的源应被换掉");
    assert_eq!(bytes, body, "内容必须正确");
    assert_eq!(index, 1, "应由第 2 个（快）源完成");
    assert!(
        elapsed < Duration::from_secs(15),
        "主连接停住后没有及时换源，耗时 {elapsed:?}（总超时是 60 秒）"
    );
    // 候选带着主连接已有的进度去连，所以是续传而不是从头下
    let offset = fast_offset.load(Ordering::SeqCst);
    assert_ne!(offset, u64::MAX, "候选请求没有带 Range");
    assert_eq!(
        offset,
        64 * 1024,
        "候选应从主连接已有的进度续传，实际偏移 {offset}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ============ 13. 没有候选可换时，读超时让停住的连接及时失败 ============

#[tokio::test]
async fn stalled_source_fails_at_read_timeout_without_waiting_for_total_timeout() {
    // 单源挂住：竞速帮不上忙。读超时 2 秒、总超时 60 秒 ——
    // 必须在读超时附近失败并返回可重试错误，而不是拖到总超时。
    let body = payload(3 * 1024 * 1024);
    let (stalled_addr, hits, _) = serve(body.clone(), Behavior::stall(0)).await;
    let dir = temp_dir("read-timeout");

    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        race::download(
            &[source_read_timeout(stalled_addr, 1, Duration::from_secs(2))],
            &dir.join("p.part"),
            Some(body.len() as u64),
            |_, _, _, _| {},
            expect_bytes(body),
        ),
    )
    .await;
    let elapsed = started.elapsed();

    let error = result
        .expect("读超时必须让下载返回，而不是挂到测试自己的超时")
        .expect_err("挂住的源不应成功");
    assert!(
        error.retryable(),
        "读超时属于连接类错误，换个源才有意义: {error}"
    );
    // 一次读超时 2 秒，原地重试一次（间隔 1 秒），再超时 2 秒 ≈ 5 秒
    assert!(
        elapsed >= Duration::from_secs(2) && elapsed < Duration::from_secs(12),
        "应在读超时附近返回，实际 {elapsed:?}（总超时是 60 秒）"
    );
    assert!(
        hits.load(Ordering::SeqCst) >= 2,
        "可重试的失败应原地再试一次，实际请求 {} 次",
        hits.load(Ordering::SeqCst)
    );
    std::fs::remove_dir_all(&dir).ok();
}
