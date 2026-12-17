//! 后台签到凭据的本地存储：加密文件，不再塞进系统凭据库。
//!
//! Windows 凭据管理器单个通用凭据的 blob 上限是 2560 字节（UTF-16 下约 1280 字符），
//! 而 WorkBuddy 登录一次拿到的整份授权（accessToken + refreshToken + 字段）约 6.5 KB，
//! 直接写进系统凭据库必然失败（`keyring` 报长度超限）。这里改成数据目录里的加密文件
//! `daily-credentials.dat`：内容是「任务 id → 凭据文本」的映射，用 [`crate::store`] 的
//! AES-256-GCM 加密（设备密钥仍放在系统凭据库里，只有 44 个字符），原子写入。
//!
//! 旧版本把凭据写在 `TimerBox.Daily` 服务下：第一次读取时自动搬进文件并清掉旧条目，
//! 用户不用做任何事。手工令牌等老数据原样迁移。

use crate::store;
use anyhow::{Context, Result, anyhow};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 旧版本存放签到凭据的系统凭据库服务名。只用于迁移与清理。
const LEGACY_SERVICE: &str = "TimerBox.Daily";
const FILE_NAME: &str = "daily-credentials.dat";

/// 读-改-写必须串行：调度线程、命令线程、云同步线程都可能同时写同一份文件。
static LOCK: Mutex<()> = Mutex::new(());

fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

fn read_map(data_dir: &Path) -> Result<BTreeMap<String, String>> {
    let path = data_file(data_dir);
    let raw = match fs::read(&path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(anyhow!("读取本机授权凭据文件失败: {e}")),
    };
    if raw.is_empty() {
        return Ok(BTreeMap::new());
    }
    let text = String::from_utf8_lossy(&raw);
    let plain =
        store::decrypt(&text).context("本机授权凭据文件无法解密（密钥不可用或文件损坏）")?;
    serde_json::from_slice(&plain).context("本机授权凭据文件内容损坏")
}

fn write_map(data_dir: &Path, map: &BTreeMap<String, String>) -> Result<()> {
    let plain = serde_json::to_vec(map).context("序列化本机授权凭据失败")?;
    let enc = store::encrypt(&plain)?;
    crate::atomic::write(&data_file(data_dir), enc.as_bytes()).context("写入本机授权凭据文件失败")
}

fn legacy_get(id: &str) -> Option<String> {
    crate::vault::get(LEGACY_SERVICE, id).ok().flatten()
}

fn legacy_delete(id: &str) {
    let _ = crate::vault::delete(LEGACY_SERVICE, id);
}

/// 读取某个任务的签到凭据。文件里没有时回落到旧系统凭据库，读到就顺手迁过来。
pub fn load(data_dir: &Path, id: &str) -> Result<String, String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let map = read_map(data_dir).map_err(|e| format!("{e:#}"))?;
    if let Some(value) = map.get(id) {
        return Ok(value.clone());
    }
    let Some(value) = legacy_get(id) else {
        return Err("未找到授权凭据，请重新授权".into());
    };
    let mut next = map;
    next.insert(id.to_string(), value.clone());
    match write_map(data_dir, &next) {
        Ok(()) => legacy_delete(id),
        Err(e) => log::warn!("旧签到凭据迁入本机加密文件失败: {e:#}"),
    }
    Ok(value)
}

/// 写入（覆盖）某个任务的签到凭据。整份文件重新加密并原子替换。
pub fn save(data_dir: &Path, id: &str, value: &str) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut map = read_map(data_dir).map_err(|e| format!("{e:#}"))?;
    if map.get(id).map(String::as_str) != Some(value) {
        map.insert(id.to_string(), value.to_string());
        write_map(data_dir, &map).map_err(|e| format!("授权凭据无法保存到本机：{e:#}"))?;
    }
    if legacy_get(id).is_some() {
        legacy_delete(id);
    }
    Ok(())
}

/// 删除某个任务的签到凭据；不存在视为成功。旧凭据库里的同名条目一并清掉。
pub fn delete(data_dir: &Path, id: &str) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let erased = match read_map(data_dir) {
        Ok(mut map) => {
            if map.remove(id).is_some() {
                write_map(data_dir, &map).map_err(|e| format!("删除本机授权凭据失败：{e:#}"))?;
            }
            Ok(())
        }
        Err(e) => Err(format!("{e:#}")),
    };
    if erased.is_ok() {
        legacy_delete(id);
    }
    erased
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "timerbox-daily-store-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn clean(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    /// WorkBuddy 的整份授权约 6.5 KB，远超 Windows 凭据库 2560 字节的 blob 上限。
    /// 加密文件必须能原样存下、原样读回，而且文件本身不能出现明文令牌。
    #[test]
    fn roundtrips_a_workbuddy_sized_credential() {
        let dir = temp_dir("long");
        let id = format!("workbuddy-{}", uuid::Uuid::new_v4());
        let payload = format!(
            r#"{{"token":"{}","refresh_token":"{}","uid":"u-1","domain":"www.workbuddy.cn","expires_at":1800000000}}"#,
            "a".repeat(3104),
            "b".repeat(3104)
        );
        save(&dir, &id, &payload).expect("超长凭据应能保存");
        assert!(payload.len() > 6_000);

        let raw = fs::read_to_string(data_file(&dir)).unwrap();
        assert!(
            !raw.contains("aaaa"),
            "凭据文件必须是密文，不能出现明文令牌"
        );
        assert_eq!(load(&dir, &id).unwrap(), payload);

        // 覆盖写回（续期轮换）后读到的是新值
        let rotated = payload.replace("bbbb", "cccc");
        save(&dir, &id, &rotated).unwrap();
        assert_eq!(load(&dir, &id).unwrap(), rotated);
        clean(&dir);
    }

    #[test]
    fn keeps_multiple_accounts_and_deletes_one_without_touching_others() {
        let dir = temp_dir("multi");
        let a = format!("a-{}", uuid::Uuid::new_v4());
        let b = format!("b-{}", uuid::Uuid::new_v4());
        save(&dir, &a, "token-a").unwrap();
        save(&dir, &b, "token-b").unwrap();
        assert_eq!(load(&dir, &a).unwrap(), "token-a");
        assert_eq!(load(&dir, &b).unwrap(), "token-b");

        delete(&dir, &a).unwrap();
        assert!(load(&dir, &a).is_err());
        assert_eq!(load(&dir, &b).unwrap(), "token-b");
        // 删不存在的不报错
        delete(&dir, &a).unwrap();
        clean(&dir);
    }

    /// 旧版本把凭据存在系统凭据库：第一次读到就搬进文件，旧条目清理掉。
    #[test]
    fn migrates_legacy_keyring_entry_on_first_read() {
        let dir = temp_dir("legacy");
        let id = format!("legacy-{}", uuid::Uuid::new_v4());
        crate::vault::set(LEGACY_SERVICE, &id, "old-hand-token").unwrap();
        assert!(crate::vault::get(LEGACY_SERVICE, &id).unwrap().is_some());

        assert_eq!(load(&dir, &id).unwrap(), "old-hand-token");
        assert!(
            crate::vault::get(LEGACY_SERVICE, &id).unwrap().is_none(),
            "迁移后应清掉旧条目"
        );
        assert!(data_file(&dir).exists());
        // 第二次读取走文件，不再依赖凭据库
        assert_eq!(load(&dir, &id).unwrap(), "old-hand-token");

        // 删除同时清理旧凭据库，避免残留
        crate::vault::set(LEGACY_SERVICE, &id, "stale").unwrap();
        delete(&dir, &id).unwrap();
        assert!(crate::vault::get(LEGACY_SERVICE, &id).unwrap().is_none());
        clean(&dir);
    }

    /// 文件损坏时不能当成空表覆盖掉：读取报错，写入也拒绝覆盖原文件。
    #[test]
    fn corrupt_file_is_reported_and_not_overwritten() {
        let dir = temp_dir("corrupt");
        fs::write(data_file(&dir), "not-a-valid-ciphertext").unwrap();
        let before = fs::read(data_file(&dir)).unwrap();
        let id = format!("c-{}", uuid::Uuid::new_v4());
        crate::vault::set(LEGACY_SERVICE, &id, "recovery-copy").unwrap();
        assert!(load(&dir, &id).is_err());
        assert!(save(&dir, &id, "new").is_err());
        assert!(delete(&dir, &id).is_err());
        assert_eq!(
            crate::vault::get(LEGACY_SERVICE, &id).unwrap().as_deref(),
            Some("recovery-copy")
        );
        assert_eq!(
            fs::read(data_file(&dir)).unwrap(),
            before,
            "损坏的文件必须原样保留"
        );
        legacy_delete(&id);
        clean(&dir);
    }
}
