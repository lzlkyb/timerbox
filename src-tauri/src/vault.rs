//! 系统凭据库的统一封装（Windows 凭据管理器 / macOS 钥匙串）。
//!
//! 本地加密数据的「设备密钥」放在这里，而不是跟着二进制一起分发：
//! 只拿到 `*.dat` 文件的人解不开内容。读取失败时调用方自行决定回落策略
//! （[`crate::store`] 会暂时沿用旧的本地密钥，不阻断软件使用）。
//!
//! 测试构建用进程内内存表替代真实凭据库：单元测试临时目录很多，直接写
//! 系统凭据库既会污染用户真实条目，也会让并行测试互相干扰。

/// 读一条凭据。不存在返回 `Ok(None)`，其余错误原样带描述。
pub fn get(service: &str, id: &str) -> Result<Option<String>, String> {
    backend::get(service, id)
}

/// 写一条凭据（已存在则覆盖）。
pub fn set(service: &str, id: &str, secret: &str) -> Result<(), String> {
    backend::set(service, id, secret)
}

/// 删一条凭据；不存在视为成功。
pub fn delete(service: &str, id: &str) -> Result<(), String> {
    backend::delete(service, id)
}

#[cfg(not(test))]
mod backend {
    fn entry(service: &str, id: &str) -> Result<keyring::Entry, String> {
        if !cfg!(any(windows, target_os = "macos")) {
            return Err("当前平台没有系统凭据库".into());
        }
        keyring::Entry::new(service, id).map_err(|e| format!("无法打开系统凭据库: {e}"))
    }

    pub fn get(service: &str, id: &str) -> Result<Option<String>, String> {
        match entry(service, id)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("读取系统凭据库失败: {e}")),
        }
    }

    pub fn set(service: &str, id: &str, secret: &str) -> Result<(), String> {
        entry(service, id)?
            .set_password(secret)
            .map_err(|e| format!("写入系统凭据库失败: {e}"))
    }

    pub fn delete(service: &str, id: &str) -> Result<(), String> {
        match entry(service, id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("删除系统凭据失败: {e}")),
        }
    }
}

#[cfg(test)]
mod backend {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    static MAP: LazyLock<Mutex<HashMap<(String, String), String>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub fn get(service: &str, id: &str) -> Result<Option<String>, String> {
        let map = MAP.lock().unwrap_or_else(|e| e.into_inner());
        Ok(map.get(&(service.into(), id.into())).cloned())
    }

    pub fn set(service: &str, id: &str, secret: &str) -> Result<(), String> {
        MAP.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((service.into(), id.into()), secret.into());
        Ok(())
    }

    pub fn delete(service: &str, id: &str) -> Result<(), String> {
        MAP.lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(service.into(), id.into()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_delete_roundtrip() {
        assert_eq!(get("svc-test", "id-1").unwrap(), None);
        set("svc-test", "id-1", "secret").unwrap();
        assert_eq!(get("svc-test", "id-1").unwrap().as_deref(), Some("secret"));
        delete("svc-test", "id-1").unwrap();
        assert_eq!(get("svc-test", "id-1").unwrap(), None);
        // 再删一次不报错
        delete("svc-test", "id-1").unwrap();
    }
}
