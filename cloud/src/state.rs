//! 进程内共享状态：连接池、密钥环、配置、登录失败计数。

use sqlx::SqlitePool;
use std::sync::Arc;

use crate::auth::LoginFailures;
use crate::config::Config;
use crate::crypto::Keyring;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub keys: Arc<Keyring>,
    pub config: Arc<Config>,
    pub login_failures: Arc<LoginFailures>,
    /// 配对失败计数：配对码空间很大，这里只防脚本乱试
    pub pair_failures: Arc<LoginFailures>,
}

impl AppState {
    pub fn new(pool: SqlitePool, keys: Keyring, config: Config) -> Self {
        Self {
            pool,
            keys: Arc::new(keys),
            config: Arc::new(config),
            login_failures: Arc::new(LoginFailures::default()),
            pair_failures: Arc::new(LoginFailures::default()),
        }
    }
}
