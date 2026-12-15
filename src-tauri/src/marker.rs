//! 自动执行标记：记录「某个任务今天是否已经自动跑过」以及对应的时间点。
//! 调度线程重启（含开机自启、崩溃后重开）时靠它判断要不要补跑，
//! 避免每次启动都重复执行一遍，也避免错过执行点后当天直接空过。
//!
//! 按任务 id 分开记录：刷步和签到的时间表不同，共用一个标记会让后跑的那个
//! 因为「今天已经跑过」而整天不执行。
//!
//! 明文 JSON：只含日期和时间点，不含账号/密码/token。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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

/// 全任务的标记集合。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerBook {
    /// task_id -> 标记。用 BTreeMap 让落盘顺序稳定，便于人工查看。
    #[serde(default)]
    pub tasks: BTreeMap<String, Marker>,
}

impl MarkerBook {
    pub fn get(&self, task_id: &str) -> Marker {
        self.tasks.get(task_id).cloned().unwrap_or_default()
    }

    pub fn set(&mut self, task_id: &str, date: &str, slot: &str) {
        self.tasks.insert(
            task_id.to_string(),
            Marker {
                date: date.to_string(),
                slot: slot.to_string(),
            },
        );
    }
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("sched_marker.json")
}

/// 读取标记；文件缺失或损坏都退回默认值（宁可多补跑一次，也不能因此不执行）。
///
/// 兼容 v1 的单任务格式 `{"date":"2026-12-10","slot":"22:49"}`：
/// 那时只有刷步，标记天然属于 `zepp-step`。不兼容会导致升级后
/// 「今天明明跑过」被读成「没跑过」，开机就多刷一次。
pub fn load(data_dir: &Path) -> MarkerBook {
    let raw = match fs::read(data_file(data_dir)) {
        Ok(v) => v,
        Err(_) => return MarkerBook::default(),
    };
    let val: serde_json::Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return MarkerBook::default(),
    };

    if val.get("tasks").is_some() {
        return serde_json::from_value(val).unwrap_or_default();
    }
    // v1 形状：顶层直接是 {date, slot}
    match serde_json::from_value::<Marker>(val) {
        Ok(m) if !m.date.is_empty() => {
            let mut book = MarkerBook::default();
            book.tasks
                .insert(crate::config::ZEPP_STEP_ID.to_string(), m);
            book
        }
        _ => MarkerBook::default(),
    }
}

pub fn save(data_dir: &Path, book: &MarkerBook) {
    if let Ok(json) = serde_json::to_vec(book) {
        let _ = crate::atomic::write(&data_file(data_dir), &json);
    }
}

/// 记录某任务已执行。读改写是原子的（单进程内唯一写者，且落盘走原子替换）。
pub fn mark(data_dir: &Path, task_id: &str, date: &str, slot: &str) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = load(data_dir);
    book.set(task_id, date, slot);
    save(data_dir, &book);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_marker_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mark_then_load_roundtrip() {
        let dir = tmp();
        mark(&dir, "zepp-step", "2026-12-10", "08:30");
        let book = load(&dir);
        let m = book.get("zepp-step");
        assert_eq!(m.date, "2026-12-10");
        assert_eq!(m.slot, "08:30");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn markers_are_isolated_per_task() {
        // 刷步 08:30 跑过，不能导致签到也被判定「今天跑过」
        let dir = tmp();
        mark(&dir, "zepp-step", "2026-12-10", "08:30");
        let book = load(&dir);
        assert_eq!(book.get("zepp-step").date, "2026-12-10");
        assert_eq!(book.get("signin").date, "", "其它任务必须是空的");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn marking_one_task_does_not_clobber_another() {
        let dir = tmp();
        mark(&dir, "zepp-step", "2026-12-10", "08:30");
        mark(&dir, "signin", "2026-12-10", "09:00");
        let book = load(&dir);
        assert_eq!(book.get("zepp-step").slot, "08:30");
        assert_eq!(book.get("signin").slot, "09:00");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_single_marker_is_attributed_to_zepp_step() {
        // v1 格式只可能是刷步写的；读成空会导致升级当天重复刷一次
        let dir = tmp();
        fs::write(data_file(&dir), br#"{"date":"2026-12-09","slot":"22:49"}"#).unwrap();
        let book = load(&dir);
        assert_eq!(book.get("zepp-step").date, "2026-12-09");
        assert_eq!(book.get("zepp-step").slot, "22:49");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn garbage_marker_falls_back_to_default() {
        // 标记文件损坏不能反过来阻止执行：应视为「今天没跑过」
        let dir = tmp();
        fs::write(data_file(&dir), b"{not json").unwrap();
        assert_eq!(load(&dir), MarkerBook::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_legacy_marker_is_treated_as_unrun() {
        // v1 的默认值（空 date）等价于「没跑过」，不能当成有效记录塞进 book
        let dir = tmp();
        fs::write(data_file(&dir), br#"{"date":"","slot":""}"#).unwrap();
        assert!(load(&dir).tasks.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
