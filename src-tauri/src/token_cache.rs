//! Token 缓存：避免每次刷步都完整登录（本地同 IP 频繁登录会撞 429）。
//! 缓存项 = app_token + user_id + device_id；加密落盘 tokens.dat。
//! 失效判定交给调用方：用缓存 token 查设备，失败则清缓存重新登录。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::store;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedToken {
    pub app_token: String,
    pub user_id: String,
    pub device_id: String,
    pub device_name: String,
    /// 写入时的 Unix 秒
    pub saved_at: i64,
}

pub type TokenMap = HashMap<String, CachedToken>;

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("tokens.dat")
}

pub fn load(data_dir: &Path) -> TokenMap {
    let raw = match fs::read(data_file(data_dir)) {
        Ok(v) => v,
        Err(_) => return HashMap::new(),
    };
    let text = String::from_utf8_lossy(&raw);
    match store::decrypt(&text) {
        Ok(plain) => serde_json::from_slice(&plain).unwrap_or_default(),
        Err(_) => HashMap::new(),
    }
}

pub fn save(data_dir: &Path, tokens: &TokenMap) -> Result<()> {
    let plain = serde_json::to_vec(tokens).context("序列化 token 缓存失败")?;
    let enc = store::encrypt(&plain)?;
    crate::atomic::write(&data_file(data_dir), enc.as_bytes()).context("写入 token 缓存失败")
}

/// 清理某账号缓存（token 失效时调用）。
pub fn invalidate(tokens: &mut TokenMap, user: &str) {
    tokens.remove(user);
}
