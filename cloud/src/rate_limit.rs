//! 进程内滑动窗口限流：单实例部署够用，重启清零。
//!
//! 用于下单、误付认领等低频写接口的按租户限流，避免脚本刷接口或铺单占坑。

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// 最多跟踪的 key 数量，超出后先清理过期窗口，仍超出再删最旧的一条。
const MAX_TRACKED: usize = 4096;

pub struct RateLimiter {
    window_secs: i64,
    limit: usize,
    inner: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl RateLimiter {
    pub fn new(window_secs: i64, limit: usize) -> Self {
        Self {
            window_secs,
            limit,
            inner: Mutex::new(HashMap::new()),
        }
    }

    /// 判断这次请求是否允许：窗口内已有次数小于阈值则记录并返回 true，否则返回 false（不记录）。
    pub fn allow(&self, key: &str, now: i64) -> bool {
        let cutoff = now - self.window_secs;
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !map.contains_key(key) && map.len() >= MAX_TRACKED {
            map.retain(|_, q| q.back().is_some_and(|last| *last > cutoff));
            if map.len() >= MAX_TRACKED
                && let Some(oldest) = map
                    .iter()
                    .filter_map(|(k, q)| q.back().map(|last| (k.clone(), *last)))
                    .min_by_key(|(_, last)| *last)
                    .map(|(k, _)| k)
            {
                map.remove(&oldest);
            }
        }
        let q = map.entry(key.to_string()).or_default();
        while q.front().is_some_and(|t| *t <= cutoff) {
            q.pop_front();
        }
        if q.len() >= self.limit {
            return false;
        }
        q.push_back(now);
        true
    }

    /// 只查询是否还有配额，不记录本次请求。
    pub fn has_room(&self, key: &str, now: i64) -> bool {
        let cutoff = now - self.window_secs;
        let map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(key) {
            Some(q) => q.iter().filter(|t| **t > cutoff).count() < self.limit,
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_up_to_limit_then_blocks_until_window_slides() {
        let l = RateLimiter::new(60, 3);
        assert!(l.allow("t1", 1_000));
        assert!(l.allow("t1", 1_001));
        assert!(l.allow("t1", 1_002));
        assert!(!l.allow("t1", 1_003));
        assert!(!l.has_room("t1", 1_003));
        // 另一租户不受影响
        assert!(l.allow("t2", 1_003));
        // 滑出窗口后恢复
        assert!(l.allow("t1", 1_061));
    }

    #[test]
    fn blocked_attempts_do_not_extend_the_window() {
        let l = RateLimiter::new(60, 1);
        assert!(l.allow("k", 100));
        assert!(!l.allow("k", 120));
        assert!(!l.allow("k", 150));
        assert!(l.allow("k", 160));
    }
}
