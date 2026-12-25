use anyhow::{Context, Result};
use timerbox_cloud::{auth, config::Config, crypto::Keyring, db, state::AppState, web, workers};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    // 切换版本前要能在没有挂载数据库和密钥的容器里核验镜像。
    match std::env::args().nth(1).as_deref() {
        Some("--version-json") => {
            println!("{}", timerbox_cloud::version::manifest());
            return Ok(());
        }
        Some("--version" | "-V") => {
            println!(
                "timerbox-cloud {} ({})",
                env!("CARGO_PKG_VERSION"),
                timerbox_cloud::version::REVISION
            );
            return Ok(());
        }
        _ => {}
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "timerbox_cloud=info".into()),
        )
        .init();

    let cfg = Config::from_env()?;

    let keys = if cfg.master_key.exists() {
        Keyring::from_path(&cfg.master_key)?
    } else if cfg.ephemeral_key {
        tracing::warn!(
            "主密钥文件 {} 不存在：使用进程内随机密钥，重启后已存凭据将无法解开",
            cfg.master_key.display()
        );
        Keyring::random()
    } else {
        anyhow::bail!(
            "找不到主密钥文件 {}。{}",
            cfg.master_key.display(),
            timerbox_cloud::config::MASTER_KEY_HINT
        );
    };

    let pool = db::connect(&cfg.db).await.context("打开数据库失败")?;
    if let (Some(email), Some(password)) = (&cfg.admin_email, &cfg.admin_password) {
        auth::ensure_admin(&pool, email, password).await?;
    }

    timerbox_cloud::membership_downgrade::reconcile_legacy_tasks(
        &pool,
        chrono::Utc::now().timestamp(),
    )
    .await
    .context("核对历史会员云端任务额度失败")?;
    let addr = cfg.bind.clone();
    let state = std::sync::Arc::new(AppState::new(pool, keys, cfg));
    let app = web::router(AppState::clone(&state));
    let listener = TcpListener::bind(&addr).await.context("监听端口失败")?;
    let stop = state.workers.clone();
    tracing::info!("timerbox-cloud 监听 {addr}");
    // with_connect_info：把 TCP 对端地址放进请求扩展，供 client_ip 判断
    // 「这次请求是不是来自可信代理」。不加的话拿不到对端，只能盲信 X-Forwarded-For。
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move { stop.shutdown().await });
    let mut service = std::pin::pin!(async {
        let (result, ()) = tokio::join!(
            async {
                let result = server.await;
                state.workers.stop();
                result
            },
            workers::run(state.clone())
        );
        result
    });
    tokio::select! {
        result = &mut service => return Ok(result?),
        _ = shutdown_signal() => state.workers.stop(),
    }
    match tokio::time::timeout(std::time::Duration::from_secs(25), service).await {
        Ok(result) => result?,
        Err(_) => tracing::warn!("后台收尾超过 25 秒，未完成作业由后续租约回收"),
    }
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("注册 SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("收到退出信号，正在停止");
}
