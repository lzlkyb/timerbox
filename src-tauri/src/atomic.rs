//! 原子文件写入：临时文件 + fsync + rename 替换。
//! 配置与 token 缓存都是「单文件全量重写」，直接 fs::write 一旦中途断电/崩溃，
//! 会留下半截文件，下次 load 解析失败静默退回默认值 —— 账号密码全部丢失。

use anyhow::{Context, Result, anyhow};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// 原子写入：要么是旧内容，要么是完整新内容，不会留下半截文件。
pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("路径没有父目录: {}", path.display()))?;
    fs::create_dir_all(dir).context("创建数据目录失败")?;

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("文件名非法: {}", path.display()))?;
    // 临时名必须唯一：写入既可能来自命令线程，也可能来自调度线程、云同步线程或
    // `spawn_blocking` 里的后台任务（如绑定授权），固定名会让两处写入互相截断
    // 对方的临时文件。
    let tmp = dir.join(format!(".{}.{}.tmp", name, uuid::Uuid::new_v4()));

    {
        let mut f = fs::File::create(&tmp).context("创建临时文件失败")?;
        f.write_all(data).context("写临时文件失败")?;
        // 必须先落盘，否则 rename 成功后内容仍可能在系统缓存里
        f.sync_all().context("刷新临时文件失败")?;
    }

    // Windows 上目标文件可能被杀软/索引服务短暂占用，rename 会报共享冲突，重试几次
    let mut last_err = None;
    for _ in 0..5 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(anyhow!(
        "替换 {} 失败: {}",
        path.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "未知原因".into())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("timerbox_atomic_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn writes_and_overwrites_existing_file() {
        let dir = tmp_dir();
        let p = dir.join("config.dat");

        write(&p, b"v1").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v1");

        // 覆盖更长的内容，确认不会残留旧数据尾部
        write(&p, b"v2-longer-content").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v2-longer-content");
        assert!(tmp_leftovers(&dir) == 0, "临时文件应被清理");

        let _ = fs::remove_dir_all(&dir);
    }

    fn tmp_leftovers(dir: &Path) -> usize {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count()
    }

    #[test]
    fn concurrent_writes_to_same_file_all_succeed() {
        // 历史上临时文件用固定名，并发写同一文件时 rename 会因 tmp 被别的线程
        // 拿走而失败（实测 480 次里 7 次），表现为偶发「保存失败」。
        let dir = tmp_dir();
        let p = dir.join("config.dat");
        let errs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let mut handles = Vec::new();
        for t in 0..8u32 {
            let p = p.clone();
            let errs = std::sync::Arc::clone(&errs);
            handles.push(std::thread::spawn(move || {
                for i in 0..40u32 {
                    let payload = format!(
                        "t{}-i{}-{}",
                        t,
                        i,
                        "x".repeat(((t * 37 + i * 11) % 900) as usize)
                    );
                    if write(&p, payload.as_bytes()).is_err() {
                        errs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        assert_eq!(
            errs.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "并发写入不应失败"
        );
        // 最终内容必须是某一次完整写入，不能是几次写入拼接的产物
        let txt = fs::read_to_string(&p).unwrap();
        assert!(
            txt.starts_with('t') && txt.contains("-i"),
            "最终内容撕裂: {}",
            &txt[..txt.len().min(40)]
        );
        assert_eq!(tmp_leftovers(&dir), 0, "并发写入后不应残留临时文件");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn creates_missing_directory() {
        let dir = tmp_dir();
        let p = dir.join("nested/deep/x.dat");
        write(&p, b"ok").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"ok");
        let _ = fs::remove_dir_all(&dir);
    }
}
