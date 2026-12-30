//! 安装目录内按北京时间去重。磁盘上只有计数状态和待重试的批次，无固定安装标识。
use crate::{
    cloud::store,
    install_event::{First, InstallEvent, Login},
};
use chrono::{Datelike, NaiveDate, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::mpsc, time::Duration};
use tauri::{AppHandle, Manager};

const TTL: i64 = 48 * 3600;
fn date(at: i64) -> NaiveDate {
    (chrono::DateTime::from_timestamp(at, 0).unwrap_or_default() + chrono::Duration::hours(8))
        .date_naive()
}

#[derive(Serialize, Deserialize, Default)]
struct Queue {
    origin: String,
    last_confirmed: Option<String>,
    days: Vec<Day>,
}
#[derive(Serialize, Deserialize)]
struct Day {
    started: i64,
    login: Login,
    automatic: bool,
    confirmed: Option<Login>,
    auto_sent: bool,
    pending: Option<InstallEvent>,
    next: i64,
    failures: u32,
    #[serde(default)]
    stopped: bool,
}
impl Day {
    fn dirty(&self) -> bool {
        !self.stopped && (self.confirmed != Some(self.login) || self.automatic != self.auto_sent)
    }
    fn prepare(&mut self, last: Option<NaiveDate>) -> InstallEvent {
        // 一旦可能发出，重试必须使用原来的编号和内容。之后的变化留给下一批。
        if let Some(event) = &self.pending {
            return event.clone();
        }
        let day = date(self.started);
        let event = InstallEvent {
            batch: uuid::Uuid::new_v4().to_string(),
            day: day.to_string(),
            first: self.confirmed.is_none().then(|| First {
                platform: std::env::consts::OS.into(),
                version: env!("CARGO_PKG_VERSION").into(),
                week: last.is_none_or(|d| d.iso_week() != day.iso_week()),
                month: last.is_none_or(|d| (d.year(), d.month()) != (day.year(), day.month())),
            }),
            previous: self.confirmed,
            login: self.login,
            automatic: self.automatic && !self.auto_sent,
        };
        self.pending = Some(event.clone());
        event
    }
    fn retry(&mut self, now: i64) {
        self.next =
            now + (60_i64 << self.failures.min(6)).min(3600) + rand::thread_rng().gen_range(0..60);
        self.failures += 1;
    }
}
impl Queue {
    fn observe(&mut self, at: i64, login: Login, automatic: bool) -> bool {
        let day = date(at);
        if let Some(d) = self.days.iter_mut().find(|d| date(d.started) == day) {
            if login <= d.login && (!automatic || d.automatic) {
                return false;
            }
            d.login = d.login.max(login);
            d.automatic |= automatic;
        } else {
            self.days.push(Day {
                started: at,
                login,
                automatic,
                confirmed: None,
                auto_sent: false,
                pending: None,
                next: at + rand::thread_rng().gen_range(60..=900),
                failures: 0,
                stopped: false,
            });
            self.days.sort_by_key(|d| d.started);
        }
        true
    }
    fn prune(&mut self, now: i64) {
        // 保留前一天的确认状态，以便跨午夜才结束的任务只能补分类，不能再加一次活跃。
        self.days.retain(|d| d.started > now - TTL);
    }
    fn confirm(&mut self, index: usize, event: &InstallEvent) {
        if event.first.is_some() {
            self.last_confirmed = Some(event.day.clone());
        }
        let d = &mut self.days[index];
        d.confirmed = Some(event.login);
        d.auto_sent |= event.automatic;
        d.pending = None;
        d.failures = 0;
    }
}

struct Signal {
    at: i64,
    automatic: bool,
    signed: bool,
}
fn signal(app: &AppHandle, at: i64, automatic: bool, signed: bool) {
    if let Some(tx) = app.try_state::<mpsc::SyncSender<Signal>>() {
        let _ = tx.try_send(Signal {
            at,
            automatic,
            signed,
        });
    }
}
#[tauri::command]
pub fn panel_action(app: AppHandle) {
    signal(&app, Utc::now().timestamp(), false, false)
}
pub fn executed(app: &AppHandle, at: i64, automatic: bool) {
    signal(app, at, automatic, false)
}
pub fn signed_in(app: &AppHandle) {
    signal(app, Utc::now().timestamp(), false, true)
}

pub fn start(app: &AppHandle, dir: PathBuf) {
    if cfg!(any(test, debug_assertions)) {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(32);
    app.manage(tx);
    let _ = std::thread::Builder::new()
        .name("install-counts".into())
        .spawn(move || worker(dir, rx));
}

fn worker(dir: PathBuf, rx: mpsc::Receiver<Signal>) {
    let path = dir.join("install-counts.json");
    let mut q: Queue = match std::fs::read(&path) {
        Ok(raw) => serde_json::from_slice(&raw).unwrap_or_default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Queue::default(),
        Err(_) => return,
    };
    let save = |q: &Queue| -> anyhow::Result<()> {
        crate::atomic::write(&path, &serde_json::to_vec(q)?)?;
        Ok(())
    };
    let mut signal = None;
    let mut login_uncertain = false;
    loop {
        let now = Utc::now().timestamp();
        let count = q.days.len();
        q.prune(now);
        if count != q.days.len() {
            let _ = save(&q);
        }
        let index = q.days.iter().position(Day::dirty);
        let due = index.map(|i| q.days[i].next);
        if signal.is_some() || due.is_some_and(|t| t <= now) {
            let Some(st) = store::try_load(&dir) else {
                login_uncertain = signal.is_some();
                std::thread::sleep(Duration::from_secs(60));
                continue;
            };
            let Ok(origin) = store::normalize_origin(&st.server_origin()) else {
                return;
            };
            if store::is_placeholder(&origin) {
                return;
            }
            if q.origin != origin {
                q = Queue {
                    origin,
                    ..Default::default()
                };
                let _ = save(&q);
            }
            if let Some(Signal {
                at,
                automatic,
                signed,
            }) = signal.take()
            {
                let login = if signed {
                    Login::Signed
                } else if login_uncertain || date(at) != date(now) {
                    Login::Unknown
                } else if !st.account_token.is_empty() {
                    Login::Signed
                } else {
                    Login::Guest
                };
                login_uncertain = false;
                if q.observe(at, login, automatic) {
                    let _ = save(&q);
                }
                continue;
            }
            let Some(index) = index else { continue };
            let Some(d) = q.days.get_mut(index) else {
                continue;
            };
            let event = d.prepare(q.last_confirmed.as_deref().and_then(|s| s.parse().ok()));
            // 先持久化再发，防止服务已入账但本机在收到响应前退出。
            let status = save(&q).ok().and_then(|_| post(&q.origin, &event));
            match status {
                Some(reqwest::StatusCode::NO_CONTENT) => q.confirm(index, &event),
                // 旧服务或主动停收时当日不再重试，也不在恢复后补报停收期间的批次。
                Some(reqwest::StatusCode::NOT_FOUND) => {
                    for d in &mut q.days {
                        d.stopped = true;
                        d.pending = None;
                    }
                }
                _ => q.days[index].retry(now),
            }
            let _ = save(&q);
            continue;
        }
        let sleep = due.map_or(3600, |t| (t - now).clamp(1, 3600));
        match rx.recv_timeout(Duration::from_secs(sleep as u64)) {
            Ok(s) => signal = Some(s),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
    }
}
fn post(origin: &str, event: &InstallEvent) -> Option<reqwest::StatusCode> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .and_then(|c| {
            c.post(format!("{origin}/api/installation/activity"))
                .json(event)
                .send()
        })
        .ok()
        .map(|r| r.status())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ts(when: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(when)
            .unwrap()
            .timestamp()
    }
    fn prepare(q: &mut Queue, i: usize) -> InstallEvent {
        q.days[i].prepare(q.last_confirmed.as_deref().and_then(|d| d.parse().ok()))
    }
    #[test]
    fn idle_restart_retry_and_login_are_idempotent() {
        let mut q = Queue::default();
        let t = ts("2026-12-30T11:00:00+08:00");
        assert!(q.days.is_empty());
        for _ in 0..3 {
            q.observe(t, Login::Guest, false);
        }
        assert_eq!(q.days.len(), 1);
        assert!((60..=900).contains(&(q.days[0].next - t)));
        let first = prepare(&mut q, 0);
        q.days[0].retry(t + 910);
        assert!(q.days[0].next >= t + 970);
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        q.observe(t + 920, Login::Signed, true);
        let retry = prepare(&mut q, 0);
        assert_eq!(retry.batch, first.batch);
        assert_eq!(retry.login, Login::Guest);
        q.confirm(0, &retry);
        let change = prepare(&mut q, 0);
        assert!(change.first.is_none() && change.automatic);
        assert_eq!(change.previous, Some(Login::Guest));
        assert_ne!(change.batch, first.batch);
        assert_eq!(change.login, Login::Signed);
        q.confirm(0, &change);
        assert!(!q.observe(t + 930, Login::Guest, true));
        assert!(!q.days[0].dirty());
    }
    #[test]
    fn beijing_midnight_week_and_month_reset_separately() {
        let mut q = Queue::default();
        for (at, w, m) in [
            ("2026-12-31T15:59:59Z", true, true),
            ("2026-12-31T16:00:00Z", false, true),
            ("2027-01-03T16:00:00Z", true, false),
        ] {
            let t = ts(at);
            q.prune(t);
            q.observe(t, Login::Guest, false);
            let i = q.days.iter().position(Day::dirty).unwrap();
            let e = prepare(&mut q, i);
            let f = e.first.as_ref().unwrap();
            assert_eq!((f.week, f.month), (w, m));
            q.confirm(i, &e);
            if m && !w {
                q.observe(t - 1, Login::Guest, true);
                let update = prepare(&mut q, 0);
                assert_eq!(update.day, "2026-12-31");
                assert!(update.first.is_none() && update.automatic);
                q.confirm(0, &update);
            }
        }
    }
    #[test]
    fn offline_batches_expire_without_consuming_week() {
        let mut q = Queue::default();
        let t = ts("2026-12-28T11:00:00+08:00");
        q.observe(t, Login::Guest, false);
        let _ = prepare(&mut q, 0);
        q.observe(t + 86400, Login::Signed, true);
        q.prune(t + TTL);
        assert_eq!(q.days.len(), 1);
        assert!(prepare(&mut q, 0).first.unwrap().week);
    }
    #[test]
    fn worker_keeps_paired_guest_separate_and_sends_only_counts() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = dir.join("install-counts.json");
        store::save(
            &dir,
            &store::CloudState {
                origin: origin.clone(),
                token: "dummy-pairing".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Signal {
            at: Utc::now().timestamp(),
            automatic: true,
            signed: false,
        })
        .unwrap();
        drop(tx);
        worker(dir.clone(), rx);
        let mut q: Queue = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(q.origin, origin);
        assert_eq!(q.days[0].login, Login::Guest);
        q.days[0].next = 0;
        std::fs::write(&path, serde_json::to_vec(&q).unwrap()).unwrap();
        let thread = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            let mut data = Vec::new();
            let mut buf = [0; 1024];
            while !data.ends_with(b"}") {
                let n = conn.read(&mut buf).unwrap();
                assert!(n > 0);
                data.extend_from_slice(&buf[..n]);
            }
            let data = String::from_utf8(data).unwrap().to_lowercase();
            assert!(data.starts_with("post /api/installation/activity "));
            for forbidden in [
                "authorization:",
                "cookie:",
                "device_id",
                "email",
                "token",
                "task",
            ] {
                assert!(!data.contains(forbidden));
            }
            conn.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let (tx, rx) = mpsc::sync_channel(1);
        drop(tx);
        worker(dir.clone(), rx);
        let q: Queue = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(q.days[0].confirmed, Some(Login::Guest));
        assert!(q.days[0].auto_sent && !q.days[0].dirty());
        thread.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
