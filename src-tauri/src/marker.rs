//! 自动执行标记：记录「今天是否已经自动跑过」以及对应的时间点。
//! 调度线程重启（含开机自启、崩溃后重开）时靠它判断要不要补跑，
//! 避免每次启动都重复刷一遍，也避免错过执行点后当天直接空过。
//!
//! 明文 JSON：只含日期和时间点，不含账号/密码/token。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    /// 最近一次自动执行日期，YYYY-MM-DD
    #[serde(default)]
    pub date: String,
    /// 对应的时间点，HH:MM
    #[serde(default)]
    pub slot: String,
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("sched_marker.json")
}

/// 读取标记；文件缺失或损坏都退回默认值（宁可多补跑一次，也不能因此不执行）。
pub fn load(data_dir: &Path) -> Marker {
    fs::read(data_file(data_dir))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

pub fn mark(data_dir: &Path, date: &str, slot: &str) {
    let m = Marker {
        date: date.to_string(),
        slot: slot.to_string(),
    };
    if let Ok(json) = serde_json::to_vec(&m) {
        let _ = crate::atomic::write(&data_file(data_dir), &json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_then_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("stepbot_marker_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        mark(&dir, "2026-12-10", "08:30");
        let m = load(&dir);
        assert_eq!(m.date, "2026-12-10");
        assert_eq!(m.slot, "08:30");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn garbage_marker_falls_back_to_default() {
        // 标记文件损坏不能反过来阻止执行：应视为「今天没跑过」
        let dir = std::env::temp_dir().join(format!("stepbot_marker_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(data_file(&dir), b"{not json").unwrap();

        assert_eq!(load(&dir), Marker::default());

        let _ = fs::remove_dir_all(&dir);
    }
}
