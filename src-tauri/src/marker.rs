//! 自动执行标记：记录「某个任务今天是否已经自动跑过」以及对应的时间点。
//! 调度线程重启（含开机自启、崩溃后重开）时靠它判断要不要补跑，
//! 避免每次启动都重复执行一遍，也避免错过执行点后当天直接空过。
//!
//! 按任务 id 分开记录：刷步和签到的时间表不同，共用一个标记会让后跑的那个
//! 因为「今天已经跑过」而整天不执行。
//!
//! 明文 JSON：只含日期和时间点，不含账号/密码/token。

use chrono::Datelike;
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

/// 手动/即时执行记录：不来自计划时点的本地执行，只记日期与时刻。
///
/// 与自动标记分开存，不参与调度补跑判定（手动跑一次不该让当天的定时点消失），
/// 只在开启云端执行时折算成交接标记，见 [`handoff_last`]。
pub fn manual_file(data_dir: &Path) -> PathBuf {
    data_dir.join("manual_marker.json")
}

/// 读取手动执行记录；文件缺失或损坏都当作「没执行过」。
pub fn load_manual(data_dir: &Path) -> MarkerBook {
    let raw = match fs::read(manual_file(data_dir)) {
        Ok(v) => v,
        Err(_) => return MarkerBook::default(),
    };
    serde_json::from_slice(&raw).unwrap_or_default()
}

/// 记录某任务刚在本地手动执行过（读改写走同一把锁，原子替换落盘）。
pub fn mark_manual(data_dir: &Path, task_id: &str, date: &str, slot: &str) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = load_manual(data_dir);
    book.set(task_id, date, slot);
    if let Ok(json) = serde_json::to_vec(&book) {
        let _ = crate::atomic::write(&manual_file(data_dir), &json);
    }
}

/// 开启云端执行时带进交接的「本地已执行」标记。
///
/// 云端把交接标记落成那个**计划时点**的已完成作业，之后不再补跑；手动执行的时刻
/// 不是计划时点，直接写进去对不上冲突键，所以要先折算回「当天不晚于它的最近一个
/// 计划时点」。只认今天、且今天在星期表里的记录；与自动标记取较晚者。
pub fn handoff_last(
    auto: Marker,
    manual: Marker,
    schedule: &crate::config::Schedule,
    now: chrono::DateTime<chrono::Local>,
) -> Marker {
    let today = now.format("%Y-%m-%d").to_string();
    if manual.date != today {
        return auto;
    }
    let weekday = now.weekday().num_days_from_sunday();
    if !schedule.weekdays.is_empty() && !schedule.weekdays.contains(&weekday) {
        return auto;
    }
    let Some(at) = crate::scheduler::parse_hhmm(&manual.slot) else {
        return auto;
    };
    let Some(slot) = schedule
        .times
        .iter()
        .filter_map(|t| crate::scheduler::parse_hhmm(t))
        .filter(|m| *m <= at)
        .max()
    else {
        return auto;
    };
    let folded = Marker {
        date: today,
        slot: format!("{:02}:{:02}", slot / 60, slot % 60),
    };
    if (folded.date.as_str(), folded.slot.as_str()) > (auto.date.as_str(), auto.slot.as_str()) {
        folded
    } else {
        auto
    }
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

    #[test]
    fn manual_marker_roundtrip_is_separate_from_auto_marker() {
        let dir = tmp();
        mark_manual(&dir, "zepp-step", "2026-12-17", "08:49");
        assert_eq!(
            load_manual(&dir).get("zepp-step"),
            Marker {
                date: "2026-12-17".into(),
                slot: "08:49".into()
            }
        );
        // 自动标记不能被手动记录污染，反过来也一样
        assert_eq!(load(&dir).get("zepp-step"), Marker::default());
        mark(&dir, "zepp-step", "2026-12-17", "08:00");
        assert_eq!(load_manual(&dir).get("zepp-step").slot, "08:49");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handoff_last_folds_today_manual_run_into_nearest_plan_slot() {
        use chrono::TimeZone;
        // 2026-12-17 是周四
        let now = chrono::Local
            .with_ymd_and_hms(2026, 12, 17, 8, 49, 0)
            .unwrap();
        let schedule = crate::config::Schedule {
            times: vec!["08:00".into(), "20:00".into()],
            weekdays: vec![0, 1, 2, 3, 4, 5, 6],
            jitter_mins: 0,
        };
        let manual = Marker {
            date: "2026-12-17".into(),
            slot: "08:49".into(),
        };
        let folded = handoff_last(Marker::default(), manual.clone(), &schedule, now);
        assert_eq!(
            folded,
            Marker {
                date: "2026-12-17".into(),
                slot: "08:00".into()
            },
            "08:49 的手动执行覆盖的是 08:00 那个已过时点"
        );

        // 21:00 的手动执行折算到最后一个时点 20:00
        let late = Marker {
            date: "2026-12-17".into(),
            slot: "21:00".into(),
        };
        assert_eq!(
            handoff_last(Marker::default(), late, &schedule, now).slot,
            "20:00"
        );

        // 早于当天第一个时点：覆盖不了任何计划点，保持原样
        let early = Marker {
            date: "2026-12-17".into(),
            slot: "07:30".into(),
        };
        assert_eq!(
            handoff_last(Marker::default(), early, &schedule, now),
            Marker::default()
        );

        // 昨天的记录不算
        let yesterday = Marker {
            date: "2026-12-16".into(),
            slot: "21:00".into(),
        };
        assert_eq!(
            handoff_last(Marker::default(), yesterday, &schedule, now),
            Marker::default()
        );

        // 较晚的自动标记不被更早的手动折算覆盖
        let auto = Marker {
            date: "2026-12-17".into(),
            slot: "20:00".into(),
        };
        assert_eq!(handoff_last(auto.clone(), manual, &schedule, now), auto);
    }

    #[test]
    fn handoff_last_ignores_days_outside_schedule() {
        use chrono::TimeZone;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 12, 17, 8, 49, 0)
            .unwrap();
        let schedule = crate::config::Schedule {
            times: vec!["08:00".into()],
            weekdays: vec![1], // 只周一执行，今天是周四
            jitter_mins: 0,
        };
        let manual = Marker {
            date: "2026-12-17".into(),
            slot: "08:49".into(),
        };
        assert_eq!(
            handoff_last(Marker::default(), manual, &schedule, now),
            Marker::default()
        );
    }
}
