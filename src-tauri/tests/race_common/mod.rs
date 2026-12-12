#![allow(dead_code, unused_imports)]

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

pub use std::net::SocketAddr;
pub use std::sync::Arc;
pub use std::sync::atomic::{AtomicU64, Ordering};
pub use std::time::{Duration, Instant};

pub use tokio::io::{AsyncReadExt, AsyncWriteExt};
pub use tokio::net::TcpListener;

pub use timerbox_lib::update::cache::PackageDownloadError;
pub use timerbox_lib::update::race;
pub use timerbox_lib::update::transfer::Source;

/// 端点行为。每个测试按需要组合。
#[derive(Clone, Copy, Debug)]
pub struct Behavior {
    /// 每个 chunk 之后等这么久（0 = 全速）
    pub delay: Duration,
    /// 每次写多少字节
    pub chunk: usize,
    /// 是否理睬 `Range: bytes=N-`
    pub honor_range: bool,
    /// 故意把 Content-Range 的起点写错（模拟镜像的 bug）
    pub break_range: bool,
    /// 发完这么多字节就挂住：不关连接，也不再发（模拟代理把连接吊死）
    pub stall_after: Option<usize>,
}

impl Behavior {
    pub fn fast() -> Self {
        Self {
            delay: Duration::ZERO,
            chunk: 64 * 1024,
            honor_range: true,
            break_range: false,
            stall_after: None,
        }
    }
    pub fn slow(delay_ms: u64) -> Self {
        Self {
            delay: Duration::from_millis(delay_ms),
            chunk: 8 * 1024,
            honor_range: true,
            break_range: false,
            stall_after: None,
        }
    }
    /// 发 `bytes` 个字节后挂住。`0` 表示连响应头之外的第一个字节都不发。
    pub fn stall(bytes: usize) -> Self {
        Self {
            stall_after: Some(bytes),
            ..Self::fast()
        }
    }
    pub fn ignores_range() -> Self {
        Self {
            honor_range: false,
            ..Self::fast()
        }
    }
    pub fn broken_range() -> Self {
        Self {
            break_range: true,
            ..Self::fast()
        }
    }
}

/// 起一个假服务器，返回地址、命中计数、请求偏移记录。
pub async fn serve(
    body: Vec<u8>,
    behavior: Behavior,
) -> (SocketAddr, Arc<AtomicU64>, Arc<AtomicU64>) {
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
pub fn source(addr: SocketAddr, id_byte: u8) -> Source {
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
pub fn source_read_timeout(addr: SocketAddr, id_byte: u8, read_timeout: Duration) -> Source {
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

pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox-race-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 测试用的包体：大小足够跨多个 chunk，且内容可校验。
pub fn payload(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

/// 测试里的「验签」：比对字节是否与期望一致。等价于生产里的 minisign 校验。
pub fn expect_bytes(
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
