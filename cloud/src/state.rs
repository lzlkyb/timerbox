//! 进程内共享状态：连接池、密钥环、配置、登录失败计数。

use sqlx::SqlitePool;
use std::sync::Arc;

use crate::auth::LoginFailures;
use crate::config::Config;
use crate::crypto::Keyring;

#[derive(Clone)]
pub struct AppState {
    pub started_at: std::time::Instant,
    pub pool: SqlitePool,
    pub scheduler_wake: Arc<tokio::sync::Notify>,
    pub workers: Arc<crate::workers::Workers>,
    pub keys: Arc<Keyring>,
    pub config: Arc<Config>,
    pub login_failures: Arc<LoginFailures>,
    /// 配对失败计数：配对码空间很大，这里只防脚本乱试
    pub pair_failures: Arc<LoginFailures>,
    /// `/metrics` 的短缓存（生成时刻, 文本）：整表 COUNT 不必每次抓取都重算
    pub metrics_cache: Arc<std::sync::Mutex<Option<(std::time::Instant, String)>>>,
}

impl AppState {
    pub fn new(pool: SqlitePool, keys: Keyring, config: Config) -> Self {
        Self {
            started_at: std::time::Instant::now(),
            pool,
            scheduler_wake: Arc::default(),
            workers: Arc::default(),
            keys: Arc::new(keys),
            config: Arc::new(config),
            login_failures: Arc::new(LoginFailures::default()),
            pair_failures: Arc::new(LoginFailures::default()),
            metrics_cache: Arc::new(std::sync::Mutex::new(None)),
        }
    }
}
