//! 进程内共享状态：连接池、密钥环、配置、登录失败计数。

use sqlx::SqlitePool;
use std::sync::Arc;

use crate::auth::LoginFailures;
use crate::config::Config;
use crate::crypto::Keyring;

#[derive(Clone)]
pub struct AppState {
    pub started_at: std::time::Instant,
    pub install_counts: bool,
    pub install_writer: Arc<tokio::sync::Mutex<()>>,
    pub install_limit: Arc<crate::rate_limit::RateLimiter>,
    pub pool: SqlitePool,
    pub scheduler_wake: Arc<tokio::sync::Notify>,
    pub workers: Arc<crate::workers::Workers>,
    pub keys: Arc<Keyring>,
    pub config: Arc<Config>,
    pub login_failures: Arc<LoginFailures>,
    /// 配对失败计数：配对码空间很大，这里只防脚本乱试
    pub pair_failures: Arc<LoginFailures>,
    /// 下单频率限制（每租户每分钟 3 笔新订单）
    pub order_limiter: Arc<crate::rate_limit::RateLimiter>,
    /// 误付认领/补差频率限制（每租户每小时 20 次）
    pub claim_limiter: Arc<crate::rate_limit::RateLimiter>,
    /// `/metrics` 的短缓存（生成时刻, 文本）：整表 COUNT 不必每次抓取都重算
    pub metrics_cache: Arc<std::sync::Mutex<Option<(std::time::Instant, String)>>>,
}

impl AppState {
    pub fn new(pool: SqlitePool, keys: Keyring, config: Config) -> Self {
        Self {
            started_at: std::time::Instant::now(),
            install_counts: !matches!(
                std::env::var("TIMERBOX_INSTALL_COUNTS").as_deref(),
                Ok("0" | "false" | "off")
            ),
            install_limit: Arc::new(crate::rate_limit::RateLimiter::new(1, 40)),
            install_writer: Arc::default(),
            pool,
            scheduler_wake: Arc::default(),
            workers: Arc::default(),
            keys: Arc::new(keys),
            config: Arc::new(config),
            login_failures: Arc::new(LoginFailures::default()),
            pair_failures: Arc::new(LoginFailures::default()),
            order_limiter: Arc::new(crate::rate_limit::RateLimiter::new(60, 3)),
            claim_limiter: Arc::new(crate::rate_limit::RateLimiter::new(3600, 20)),
            metrics_cache: Arc::new(std::sync::Mutex::new(None)),
        }
    }
}
