//! 竞速下载的恢复路径：碎片缓存复用与作废、尺寸上限、卡住的源被替换。
//! 假服务器与工具函数见 `race_common`。

mod race_common;
use race_common::*;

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
