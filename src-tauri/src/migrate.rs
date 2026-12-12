//! 从旧版本（stepbot）迁移到 TimerBox 时的一次性收尾工作。
//!
//! 两件事都有"不做就静默出错"的特点：
//! 1. **数据目录**：`identifier` 从 `com.stepbot.app` 改成 `com.timerbox.app` 后，
//!    `app_local_data_dir()` 换成了新目录。不做迁移的话，软件启动看到的是空配置，
//!    表现为"账号全没了、定时按默认时间跑"。旧目录里的账号密码/token 都是加密的，
//!    重新配一遍既麻烦又可能记不住密码。
//! 2. **注册表自启项**：`tauri-plugin-autostart` 用 productName 当值名。改名后它会写
//!    `TimerBox` 这个新值，但旧的 `stepbot` 值还留在注册表里、指向旧 exe。
//!    开机时两个都跑，旧版用旧 identifier 读写旧目录 —— 两份数据互相打架。
//!
//! 迁移纪律：
//! - **只复制不移动、不删除旧目录**。用户的数据宁可多占几十 KB，也不能因为
//!   一次改名就消失；万一新目录出问题，还能退回旧版本继续用。
//! - **只在目标目录确实没有配置文件时迁移**。目标已有 config.dat 说明要么迁过了，
//!   要么用户已经在新版本里配好了，此时覆盖就是数据丢失。

use std::path::{Path, PathBuf};

/// 旧版本的 identifier（数据目录名）。
pub const LEGACY_IDENTIFIER: &str = "com.stepbot.app";
/// 旧版本的 productName（注册表值名、托盘/窗口标题）。
pub const LEGACY_PRODUCT_NAME: &str = "stepbot";

/// 需要迁移的文件。不含 `config.corrupt-*` 这类留档，也不含 `.bak`。
const CARRY: [&str; 4] = [
    "config.dat",
    "tokens.dat",
    "run_log.json",
    "sched_marker.json",
];

/// 迁移结果，供启动日志与测试断言使用。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrateReport {
    /// 实际从哪个旧目录复制过来（None = 没迁移）
    pub from: Option<PathBuf>,
    /// 复制成功的文件名
    pub copied: Vec<String>,
    /// 目标已存在而跳过的文件名
    pub skipped: Vec<String>,
}

impl MigrateReport {
    pub fn did_migrate(&self) -> bool {
        self.from.is_some() && !self.copied.is_empty()
    }
}

/// 把旧数据目录的内容复制到新目录。
///
/// `new_dir` 传当前应用的 `app_local_data_dir()`；旧目录由它推出同级的
/// `com.stepbot.app`（两者都在 `%LOCALAPPDATA%` 下）。
pub fn migrate_data_dir(new_dir: &Path) -> MigrateReport {
    let mut report = MigrateReport::default();
    let Some(old_dir) = legacy_dir_of(new_dir) else {
        return report;
    };
    if !old_dir.is_dir() {
        return report;
    }
    // 目标已有配置：认为已经迁过或用户已在新版本配好，绝不覆盖
    if new_dir.join("config.dat").exists() {
        return report;
    }
    if std::fs::create_dir_all(new_dir).is_err() {
        return report;
    }

    for name in CARRY {
        let src = old_dir.join(name);
        if !src.is_file() {
            continue;
        }
        let dst = new_dir.join(name);
        if dst.exists() {
            report.skipped.push(name.to_string());
            continue;
        }
        match std::fs::copy(&src, &dst) {
            Ok(_) => report.copied.push(name.to_string()),
            Err(e) => log::error!("迁移复制 {name} 失败: {e}"),
        }
    }
    report.from = Some(old_dir);
    report
}

/// 由新数据目录推出旧数据目录（同一 parent 下的旧 identifier）。
/// 拿不到 parent 就不迁移：宁可让用户手动处理，也不能往错误位置写文件。
fn legacy_dir_of(new_dir: &Path) -> Option<PathBuf> {
    let parent = new_dir.parent()?;
    Some(parent.join(LEGACY_IDENTIFIER))
}

/// 删掉旧 productName 留下的自启注册表项。
///
/// 只在 Windows 有这个概念；失败不报错——删不掉顶多是一次多余启动，
/// 不该因为注册表权限问题让整个软件起不来。
#[cfg(windows)]
pub fn remove_legacy_autostart() {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_ALL_ACCESS};

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(run) = hkcu.open_subkey_with_flags(
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        KEY_ALL_ACCESS,
    ) else {
        return;
    };
    // 只删旧 productName 那一个值；新值由 autostart 插件自己维护
    if run.get_value::<String, _>(LEGACY_PRODUCT_NAME).is_ok() {
        match run.delete_value(LEGACY_PRODUCT_NAME) {
            Ok(()) => log::info!("已清除旧自启项 {LEGACY_PRODUCT_NAME}"),
            Err(e) => log::warn!("清除旧自启项失败: {e}"),
        }
    }
}

#[cfg(not(windows))]
pub fn remove_legacy_autostart() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_mig_{tag}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn copies_legacy_files_when_target_is_empty() {
        let root = tmp_root("happy");
        let old = root.join(LEGACY_IDENTIFIER);
        let new = root.join("com.timerbox.app");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.dat"), b"secret-cipher").unwrap();
        std::fs::write(old.join("tokens.dat"), b"tok").unwrap();

        let r = migrate_data_dir(&new);
        assert!(r.did_migrate(), "应发生迁移");
        assert_eq!(r.from.as_deref(), Some(old.as_path()));
        assert_eq!(
            std::fs::read(new.join("config.dat")).unwrap(),
            b"secret-cipher"
        );
        assert_eq!(std::fs::read(new.join("tokens.dat")).unwrap(), b"tok");
        // 旧目录必须还在：改名不能变成数据销毁
        assert!(old.join("config.dat").exists(), "旧目录不能被删");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn never_overwrites_existing_target_config() {
        // 目标已有配置 = 已经迁过或用户已在新版配好，覆盖等于数据丢失
        let root = tmp_root("noover");
        let old = root.join(LEGACY_IDENTIFIER);
        let new = root.join("com.timerbox.app");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("config.dat"), b"old").unwrap();
        std::fs::write(old.join("tokens.dat"), b"old-tok").unwrap();
        std::fs::write(new.join("config.dat"), b"new").unwrap();

        let r = migrate_data_dir(&new);
        assert!(!r.did_migrate(), "不该迁移");
        assert_eq!(std::fs::read(new.join("config.dat")).unwrap(), b"new");
        assert!(
            !new.join("tokens.dat").exists(),
            "已有配置时一个文件都不该搬"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_legacy_dir_is_a_noop() {
        let root = tmp_root("none");
        let new = root.join("com.timerbox.app");
        let r = migrate_data_dir(&new);
        assert!(!r.did_migrate());
        assert!(r.from.is_none());
        assert!(!new.exists(), "没有旧数据时不该凭空创建目录");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_files_already_present_in_target() {
        // 部分文件已存在（比如用户先跑过一次新版生成了 run_log.json）：
        // 只补缺的，不覆盖已有的
        let root = tmp_root("partial");
        let old = root.join(LEGACY_IDENTIFIER);
        let new = root.join("com.timerbox.app");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("config.dat"), b"old-cfg").unwrap();
        std::fs::write(old.join("run_log.json"), b"old-log").unwrap();
        std::fs::write(new.join("run_log.json"), b"new-log").unwrap();

        let r = migrate_data_dir(&new);
        assert_eq!(std::fs::read(new.join("config.dat")).unwrap(), b"old-cfg");
        assert_eq!(std::fs::read(new.join("run_log.json")).unwrap(), b"new-log");
        assert!(r.skipped.contains(&"run_log.json".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_corrupt_archives_and_backups() {
        // corrupt-* 是损坏留档，.bak 是临时备份，都不该跟着搬进新版本
        let root = tmp_root("junk");
        let old = root.join(LEGACY_IDENTIFIER);
        let new = root.join("com.timerbox.app");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.dat"), b"cfg").unwrap();
        std::fs::write(old.join("config.corrupt-123"), b"junk").unwrap();
        std::fs::write(old.join("tokens.bak"), b"junk").unwrap();

        migrate_data_dir(&new);
        assert!(new.join("config.dat").exists());
        assert!(!new.join("config.corrupt-123").exists());
        assert!(!new.join("tokens.bak").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
