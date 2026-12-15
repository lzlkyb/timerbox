use anyhow::{Context, Result};
use timerbox_cloud::{
    auth, config::Config, crypto::Keyring, db, executor, notify, retention, state::AppState, web,
};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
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

    let addr = cfg.bind.clone();
    let state = std::sync::Arc::new(AppState::new(pool, keys, cfg));
    let app = web::router(AppState::clone(&state));
    // 三条独立循环：执行器（慢站点不拖下一轮）、通知投递（慢 SMTP 不拖调度）、
    // 数据保留清理（每 6 小时删过期行）
    tokio::spawn(executor::run_forever(state.clone()));
    tokio::spawn(notify::run_forever(state.clone()));
    tokio::spawn(retention::run_forever(state.clone()));
    let listener = TcpListener::bind(&addr).await.context("监听端口失败")?;
    tracing::info!("timerbox-cloud 监听 {addr}");
    // with_connect_info：把 TCP 对端地址放进请求扩展，供 client_ip 判断
    // 「这次请求是不是来自可信代理」。不加的话拿不到对端，只能盲信 X-Forwarded-For。
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("收到退出信号，正在停止");
}
