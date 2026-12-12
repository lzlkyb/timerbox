//! 竞速下载：单源、切源、续传到正确偏移、Range 被忽略时的纠正。
//! 假服务器与工具函数见 `race_common`。

mod race_common;
use race_common::*;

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
