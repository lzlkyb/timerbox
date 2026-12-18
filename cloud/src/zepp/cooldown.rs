//! Zepp 登录限流时的按出口冷却与登录互斥。
//!
//! 上游按出口 IP 累计登录次数限流：一个出口撞到 429 之后，走同一个出口的其他租户
//! 若继续各自登录，只会把限流窗口越撑越长。冷却与登录锁都按出口 id 隔离：
//! 出口 A 冷却不影响出口 B；同一时刻每个出口只放一个作业完整登录。
//!
//! 状态存在进程内存（`Config` 里每进程一份），重启后清零：重启本身已过了一段时间，
//! 再试一次也合理。

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

/// 按出口隔离的冷却状态与登录互斥锁。`direct`（本机直连）与各代理出口各自一份。
#[derive(Debug, Default)]
pub struct ZeppCooldown {
    /// 出口 id → 冷却截止 Unix 秒（0 表示没在冷却）
    until: Mutex<HashMap<String, Arc<AtomicI64>>>,
    /// 出口 id → 登录互斥锁；同一出口同一时刻只放一个作业完整登录
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl ZeppCooldown {
    fn slot(&self, egress: &str) -> Arc<AtomicI64> {
        let mut map = self.until.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(egress.to_string())
            .or_insert_with(|| Arc::new(AtomicI64::new(0)))
            .clone()
    }

    /// 取某个出口的登录互斥锁（按出口隔离，不同出口互不阻塞）。
    pub fn gate(&self, egress: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.gates.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(egress.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// 这个出口还剩多少秒才允许再登录；不在冷却期返回 `None`。
    pub fn remaining(&self, egress: &str, now: i64) -> Option<i64> {
        let until = self.slot(egress).load(Ordering::SeqCst);
        (until > now).then(|| until - now)
    }

    /// 把某个出口的冷却推到 `now + secs`（不缩短已有的冷却期）。
    pub fn trip(&self, egress: &str, now: i64, secs: i64) {
        self.slot(egress).fetch_max(now + secs, Ordering::SeqCst);
    }

    /// 这个出口登录成功：只解除这个出口的冷却，别的出口不受影响。
    pub fn clear(&self, egress: &str) {
        self.slot(egress).store(0, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trip_withholds_logins_until_it_expires() {
        let cd = ZeppCooldown::default();
        cd.trip("direct", 1_000, 3_600);
        assert_eq!(cd.remaining("direct", 1_000), Some(3_600));
        assert_eq!(cd.remaining("direct", 3_000), Some(1_600));
        assert_eq!(cd.remaining("direct", 4_600), None, "到点后自动解除");
    }

    #[test]
    fn a_second_trip_never_shortens_the_cooldown() {
        let cd = ZeppCooldown::default();
        cd.trip("direct", 1_000, 7_200);
        cd.trip("direct", 1_100, 60);
        assert_eq!(
            cd.remaining("direct", 1_100),
            Some(7_100),
            "短冷却不能覆盖更长的"
        );
    }

    #[test]
    fn clear_ends_the_cooldown_early() {
        let cd = ZeppCooldown::default();
        cd.trip("direct", 1_000, 3_600);
        cd.clear("direct");
        assert_eq!(cd.remaining("direct", 1_000), None);
    }

    #[test]
    fn cooldown_is_isolated_per_egress() {
        let cd = ZeppCooldown::default();
        cd.trip("vps1", 1_000, 3_600);
        assert_eq!(cd.remaining("vps1", 1_100), Some(3_500));
        assert_eq!(
            cd.remaining("direct", 1_100),
            None,
            "一个出口冷却不能影响其它出口"
        );
        assert_eq!(cd.remaining("vps2", 1_100), None);

        // 清 vps1 的冷却不会顺手把 direct 的冷却也清掉
        cd.trip("direct", 1_000, 60);
        cd.clear("vps1");
        assert_eq!(cd.remaining("vps1", 1_100), None);
        assert_eq!(cd.remaining("direct", 1_010), Some(50));
    }

    #[test]
    fn gates_are_isolated_per_egress() {
        let cd = ZeppCooldown::default();
        let a = cd.gate("vps1");
        let b = cd.gate("vps2");
        assert!(!Arc::ptr_eq(&a, &b), "不同出口应是不同的锁");
        assert!(Arc::ptr_eq(&a, &cd.gate("vps1")), "同一出口复用同一把锁");
    }
}
