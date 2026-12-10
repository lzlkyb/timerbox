//! 执行日志：最近 N 条运行记录，JSON 明文落盘（不含密码/token）。
//! 每次运行通过 Tauri event 推给前端实时刷新。

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::runner::AccountResult;

const MAX_LOGS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub time: String,
    pub trigger: String,
    pub results: Vec<AccountResult>,
    pub success: usize,
    pub failed: usize,
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("run_log.json")
}

pub fn load(data_dir: &Path) -> Vec<RunRecord> {
    let raw = match fs::read(data_file(data_dir)) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    serde_json::from_slice(&raw).unwrap_or_default()
}

pub fn append(data_dir: &Path, record: RunRecord) -> Result<()> {
    let mut records = load(data_dir);
    records.insert(0, record);
    records.truncate(MAX_LOGS);
    let json = serde_json::to_vec_pretty(&records)?;
    crate::atomic::write(&data_file(data_dir), &json)?;
    Ok(())
}

pub fn clear(data_dir: &Path) -> Result<()> {
    crate::atomic::write(&data_file(data_dir), b"[]")?;
    Ok(())
}

pub fn make_record(trigger: &str, results: Vec<AccountResult>) -> RunRecord {
    let success = results.iter().filter(|r| r.success).count();
    let failed = results.len() - success;
    RunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        time: crate::runner::beijing_now(),
        trigger: trigger.to_string(),
        results,
        success,
        failed,
    }
}
