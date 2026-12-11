//! 端到端验证：真实清单 → 真实源派生 → 真实竞速下载 → 真实验签 → 真实落缓存。
//!
//! ## 为什么不写在这一个文件里就算完
//!
//! 集成测试（`tests/race_download.rs`）用的是自己造的假服务器，能验证协议层；
//! 但它绕过了 `sources` 的清单解析、`download_candidates` 的派生排序、以及
//! `cache` 的落盘/恢复。那三段任何一处接错，集成测试照样全绿。
//!
//! 所以要有一个真的走完全程的东西。它需要 Tauri 的 `AppHandle`（`Update` 依赖插件
//! 上下文），单独的测试进程拿不到，所以做成应用的一个隐藏参数：
//!
//! ```text
//! timerbox.exe --verify-update-channel
//! ```
//!
//! 输出每一步的真实结果，然后退出。它是**诊断工具**，不是产品功能。

use std::time::Instant;

use crate::update::{cache, race, sources, transfer};

/// 走完整链路并把每一步的结果打到 stdout。
pub fn run(app: &tauri::AppHandle) -> i32 {
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            println!("❌ 无法建立 tokio runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async { run_async(app).await })
}

async fn run_async(app: &tauri::AppHandle) -> i32 {
    println!("=== TimerBox 更新通道端到端验证 ===\n");

    // ---- 1. 清单检查 ----
    print!("[1/5] 检查清单 ... ");
    let started = Instant::now();
    let (updates, custom) = match sources::check_for_verification(app).await {
        Ok(v) => v,
        Err((msg, kind)) => {
            println!("❌ {kind}: {msg}");
            return 1;
        }
    };
    println!(
        "✅ {:?}（{} 个结果，自定义源={}）",
        started.elapsed(),
        updates.len(),
        custom
    );
    let Some(newest) = updates.first() else {
        println!("      没有新版本，链路到此为止（这本身是合法结果）");
        return 0;
    };
    println!(
        "      最新 {} → 当前 {}",
        newest.version, newest.current_version
    );

    // ---- 2. 源派生与排序 ----
    print!("[2/5] 派生下载源 ... ");
    let same_version: Vec<_> = updates
        .iter()
        .filter(|u| u.version == newest.version)
        .cloned()
        .collect();
    let candidates = sources::download_candidates(same_version, custom);
    println!("✅ 共 {} 个下载地址", candidates.len());
    for (i, c) in candidates.iter().enumerate() {
        println!("      {}. {}", i + 1, c.download_url);
    }

    // ---- 3. 竞速下载 ----
    print!("[3/5] 竞速下载 + 验签 ... ");
    // 诊断绝不能清掉用户真正的待安装包；使用独立临时目录并在所有返回路径清理。
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let scratch =
        Scratch(std::env::temp_dir().join(format!("timerbox-channel-{}", uuid::Uuid::new_v4())));
    let dir = &scratch.0;
    if let Err(error) = std::fs::create_dir_all(dir) {
        println!("无法创建诊断目录: {error}");
        return 1;
    }
    let partial = cache::partial_path(dir);
    let race_sources: Vec<transfer::Source> = candidates
        .iter()
        .map(|u| {
            let client = reqwest::Client::builder()
                .user_agent(concat!("TimerBox-verify/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(8))
                .timeout(std::time::Duration::from_secs(180))
                .build()
                .expect("建 client");
            transfer::Source {
                request: client.get(u.download_url.clone()),
                id: cache::package_id(&u.version, &u.signature),
            }
        })
        .collect();
    let mut switched = 0usize;
    let started = Instant::now();
    let outcome = race::download(
        &race_sources,
        &partial,
        None,
        |index, downloaded, total, speed| {
            if index + 1 > switched {
                switched = index + 1;
            }
            if downloaded % (256 * 1024) < 32 * 1024 {
                println!(
                    "\n      [{}] 源 {} · {} / {} · {:.0} KB/s",
                    started.elapsed().as_secs_f32(),
                    index + 1,
                    downloaded,
                    total.unwrap_or(0),
                    speed / 1024.0
                );
            }
        },
        |index, bytes| {
            let update = candidates[index].clone();
            async move {
                update.verify(&bytes).map_err(|e| {
                    crate::update::cache::PackageDownloadError::Verify(e.to_string())
                })?;
                Ok(bytes)
            }
        },
    )
    .await;
    let (index, bytes) = match outcome {
        Ok(v) => v,
        Err(e) => {
            println!("❌ {e}");
            return 1;
        }
    };
    println!(
        "\n      ✅ {} 字节，用时 {:?}，由源 {} 完成（最多切到第 {} 个）",
        bytes.len(),
        started.elapsed(),
        index + 1,
        switched
    );

    // ---- 4. 落缓存 ----
    print!("[4/5] 写入缓存 ... ");
    let update = candidates[index].clone();
    let package = cache::package_path(dir);
    if let Err(e) = cache::persist_package(&package, &update.version, &update.signature, &bytes) {
        println!("❌ {e}");
        return 1;
    }
    if let Err(e) = cache::save_metadata(&package, &update) {
        println!("❌ {e}");
        return 1;
    }
    println!(
        "✅ {}（{} 字节含 32 字节 id）",
        package.display(),
        bytes.len() + 32
    );

    // ---- 5. 从缓存读回并重新验签 ----
    print!("[5/5] 从缓存读回 + 重新验签 ... ");
    let restored = cache::cached_package(&package, &update.version, &update.signature, |b| {
        update.verify(b).is_ok()
    });
    match restored {
        Some(b) if b.len() == bytes.len() => {
            println!("✅ 一致（{} 字节）", b.len());
        }
        Some(b) => {
            println!("❌ 长度不一致：缓存 {} / 原始 {}", b.len(), bytes.len());
            return 1;
        }
        None => {
            println!("❌ 读回失败（id 或验签不通过）");
            return 1;
        }
    }

    // 清理：这是诊断，不该在用户数据目录留下一个「待安装」的假包
    cache::clear(&package);
    let _ = std::fs::remove_file(&partial);
    println!("\n✅ 全链路通过（已清理临时产物）");
    0
}
