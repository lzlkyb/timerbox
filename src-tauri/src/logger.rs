//! 分级日志，落盘到 `{data_dir}/timerbox.log`。
//!
//! ## 为什么必须有，而不继续用 `eprintln!`
//!
//! release 构建带 `windows_subsystem = "windows"`，进程**没有控制台**，stderr 写进
//! 虚空。定时任务出问题（接口变了、token 失效、线程挂了）需要事后取证，而用户
//! 看到的现象只是「今天步数没涨」——没有日志就只能靠猜和复现。
//!
//! ## 为什么自己写而不接 `tauri-plugin-log`
//!
//! 只需要「分级 + 落盘 + 轮转」，一百行足够；接插件要多一个依赖、多一套配置，
//! 而日志是启动路径上第一件要能用的东西，越简单越可靠。
//!
//! ## 写失败绝不 panic
//!
//! 日志是观测手段，不是业务。磁盘满、文件被占用（用户拿记事本打开着）都不该
//! 让刷步任务失败。所有 IO 错误一律吞掉，只保留 stderr（debug 构建）这条退路。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 单个文件上限，超过即轮转。2MB 约等于十几万行，正常使用能存几个月。
const MAX_BYTES: u64 = 2 * 1024 * 1024;
/// 保留的历史文件数，因此最多占 4 × 2MB。
const KEEP_ROTATED: usize = 3;
const LOG_NAME: &str = "timerbox.log";

/// 日志文件的绝对路径。前端「打开日志」用它，`log_path` 与写入必须同源。
pub fn log_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_NAME)
}

/// `timerbox.log` → `timerbox.log.1`
fn rotated(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

/// 依次后移：最老的丢弃，`.1` ← 当前文件。任一步失败都不影响后续（最坏是某份历史留下）。
fn rotate(path: &Path) {
    let _ = std::fs::remove_file(rotated(path, KEEP_ROTATED));
    for i in (1..KEEP_ROTATED).rev() {
        let from = rotated(path, i);
        if from.exists() {
            let _ = std::fs::rename(&from, rotated(path, i + 1));
        }
    }
    if path.exists() {
        let _ = std::fs::rename(path, rotated(path, 1));
    }
}

struct Sink {
    file: File,
    /// 已写入字节数。用它判断轮转，比每次 `metadata()` 少一次系统调用。
    written: u64,
    path: PathBuf,
}

fn open(path: &Path) -> Option<Sink> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    // 追加模式下 `written` 要从现有大小起算，否则重启后永远不触发轮转
    let written = file.metadata().map(|m| m.len()).unwrap_or(0);
    Some(Sink {
        file,
        written,
        path: path.to_owned(),
    })
}

struct FileLogger {
    /// `None` = 打开失败过（无权限/磁盘满）。仍然接受日志调用，只是写不进去。
    sink: Mutex<Option<Sink>>,
}

impl FileLogger {
    fn write_line(&self, line: &str) {
        // 毒化恢复：日志锁毒化后如果直接放弃，之后所有日志静默消失
        let mut guard = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        let Some(sink) = guard.as_mut() else {
            return;
        };
        if sink.written + line.len() as u64 > MAX_BYTES {
            rotate(&sink.path);
            match open(&sink.path) {
                Some(fresh) => *sink = fresh,
                None => return,
            }
        }
        if sink.file.write_all(line.as_bytes()).is_ok() {
            sink.written += line.len() as u64;
            // 每条都 flush：定时任务可能几小时后才有下一条，崩溃时缓冲区内容会丢
            let _ = sink.file.flush();
        }
    }
}

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let line = format!(
            "{now} {:<5} {}: {}\n",
            record.level(),
            record.target(),
            record.args()
        );
        // debug 构建同时打到 stderr，开发时不用 tail 文件
        #[cfg(debug_assertions)]
        eprint!("{line}");
        self.write_line(&line);
    }

    fn flush(&self) {
        // 与 `write_line` 一样毒化恢复：这里放弃的话，日志锁毒化后最后几行一直留在缓冲里
        let mut guard = self.sink.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sink) = guard.as_mut() {
            let _ = sink.file.flush();
        }
    }
}

/// 发布版与调试版的日志级别。
///
/// INFO 记的都是事件（触发、补跑、因授权问题暂停、通知、更新检查），没有周期性的
/// 心跳。发布版只留 WARN 的话，「今天步数没涨」时日志里一片空白，只剩结果、
/// 找不到过程 —— 而这正是本模块存在的理由。DEBUG 是开发时才看的调度细节。
pub const LEVEL: log::LevelFilter = log::LevelFilter::Info;

/// 一次性初始化。重复调用无副作用（`set_logger` 只成功一次）。
pub fn init(data_dir: &Path) {
    let path = log_path(data_dir);
    let logger: &'static FileLogger = Box::leak(Box::new(FileLogger {
        sink: Mutex::new(open(&path)),
    }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(LEVEL);
        log::info!("日志启动，级别 {LEVEL}，文件 {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("timerbox_log_{tag}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn rotating_keeps_bounded_history() {
        // 轮转必须真的移动文件，而不是覆盖同一个名字：否则大日志永远轮不掉
        let d = tmp_dir("rot");
        let path = d.join(LOG_NAME);
        std::fs::write(&path, b"current").unwrap();
        std::fs::write(rotated(&path, 1), b"one").unwrap();
        std::fs::write(rotated(&path, 2), b"two").unwrap();
        std::fs::write(rotated(&path, 3), b"three").unwrap();

        rotate(&path);

        assert!(!path.exists(), "当前文件应被移走");
        assert_eq!(std::fs::read(rotated(&path, 1)).unwrap(), b"current");
        assert_eq!(std::fs::read(rotated(&path, 2)).unwrap(), b"one");
        assert_eq!(std::fs::read(rotated(&path, 3)).unwrap(), b"two");
        // 最老的一份（three）被丢弃，历史条数不会无限增长
        assert_eq!(
            std::fs::read_dir(&d)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with(LOG_NAME))
                .count(),
            KEEP_ROTATED,
            "轮转后应恰好保留 {KEEP_ROTATED} 份"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_appends_and_survives_reopen() {
        let d = tmp_dir("write");
        let path = d.join(LOG_NAME);
        {
            let logger = FileLogger {
                sink: Mutex::new(open(&path)),
            };
            logger.write_line("first\n");
            logger.write_line("second\n");
        }
        // 重新打开（模拟重启）后仍是追加，不截断
        {
            let logger = FileLogger {
                sink: Mutex::new(open(&path)),
            };
            logger.write_line("third\n");
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "first\nsecond\nthird\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unusable_path_does_not_panic() {
        use log::Log;
        // 目录不存在 + 无法创建（父级是文件）→ 日志应静默降级而非崩溃
        let d = tmp_dir("unusable");
        let blocker = d.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let logger = FileLogger {
            sink: Mutex::new(open(&blocker.join("nested").join(LOG_NAME))),
        };
        logger.write_line("should not panic\n");
        logger.flush();
        let _ = std::fs::remove_dir_all(&d);
    }
}
