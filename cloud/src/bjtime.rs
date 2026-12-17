//! 统一按北京时间（UTC+8）展示与切日。
//!
//! 用户看到的页面、管理端统计和筛选日期都走这里，和配额业务日、执行详情里的
//! 时间戳保持同一口径。数据库里仍存 Unix 秒（UTC），只在这里换算。

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};

const OFFSET_HOURS: i64 = 8;

fn offset() -> FixedOffset {
    FixedOffset::east_opt((OFFSET_HOURS * 3600) as i32).expect("固定偏移合法")
}

/// 当前北京日期。
pub fn today() -> NaiveDate {
    (Utc::now() + Duration::hours(OFFSET_HOURS)).date_naive()
}

/// 某个北京日期 00:00 对应的 UTC 时间戳。
pub fn day_start_ts(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .expect("零点合法")
        .and_utc()
        .timestamp()
        - OFFSET_HOURS * 3600
}

/// 时间戳对应的北京日期。
pub fn date_of(ts: i64) -> Option<NaiveDate> {
    DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(&offset()).date_naive())
}

/// 面向用户的时间展示：`2026-12-17 08:36 北京时间`。
pub fn fmt(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|d| {
            d.with_timezone(&offset())
                .format("%Y-%m-%d %H:%M 北京时间")
                .to_string()
        })
        .unwrap_or_default()
}

/// 只有日期和时分，不带时区后缀（用于表头和已注明口径的报表）。
pub fn fmt_short(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|d| {
            d.with_timezone(&offset())
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// 把 RFC3339 构建时间等带时区的字符串格式化为北京时间；解析失败原样返回。
pub fn fmt_rfc3339(raw: &str) -> String {
    match DateTime::parse_from_rfc3339(raw.trim()) {
        Ok(dt) => dt
            .with_timezone(&offset())
            .format("%Y-%m-%d %H:%M 北京时间")
            .to_string(),
        Err(_) => raw.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_beijing_time_with_label() {
        // 2026-12-17 00:36 UTC = 2026-12-17 08:36 北京时间
        assert_eq!(fmt(1_797_467_760), "2026-12-17 08:36 北京时间");
        assert_eq!(fmt_short(1_797_467_760), "2026-12-17 08:36");
    }

    #[test]
    fn day_boundary_uses_beijing_midnight() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        // 北京 2026-12-17 00:00 = UTC 2026-12-16 16:00
        assert_eq!(day_start_ts(day), 1_797_436_800);
        assert_eq!(
            date_of(1_797_436_799),
            Some(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap())
        );
        assert_eq!(date_of(1_797_436_800), Some(day));
    }

    #[test]
    fn rfc3339_falls_back_when_unparseable() {
        assert_eq!(
            fmt_rfc3339("2026-12-17T00:36:00Z"),
            "2026-12-17 08:36 北京时间"
        );
        assert_eq!(fmt_rfc3339("unknown"), "unknown");
    }
}
