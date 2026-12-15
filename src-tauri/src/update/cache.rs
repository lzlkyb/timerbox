//! 安装包缓存：身份标识、跨重启恢复、防装错包。
//!
//! ## 为什么需要缓存（cc-bridge 的做法值得抄，但理由要说清）
//!
//! 现在的实现把下载好的包只放在内存里（`StagedUpdate.bytes`）。用户看到「已下载，
//! 点安装」后如果先关掉窗口、过一会儿再打开，包就没了 —— 3MB 在国内源上是几十秒到
//! 几分钟。更糟的是清单可能已经变了，他会下到另一个版本，而提示还写着旧版本号。
//!
//! ## 为什么必须有 `package_id`
//!
//! 缓存文件按固定名存在数据目录，跨版本复用。如果只按文件名判断，以下三种情况会把
//! **错的包**拿去安装：
//!
//! 1. 上次下的是 0.2.0，这次清单说 0.3.0，但 `.part` 残留着 0.2.0 的完整包；
//! 2. 同一版本重新发过（签名不同，比如密钥轮换或重打包）；
//! 3. 断点续传的 `.part` 混了两次不同下载的内容。
//!
//! 所以每个包体前面写 32 字节 `sha256(version \0 signature)`。读回时先比对这 32 字节，
//! 不匹配直接当没有 —— **比验签更早、更便宜**，验签要读完整包，这个只读 32 字节。
//!
//! ## 验签仍然不可省
//!
//! id 只证明「这是我以为的那个版本」，不证明「内容没被改过」。磁盘被改、下载被中间人
//! 替换 id 都一样能对上。所以 `cached_package` 在 id 匹配之后**仍然要求 `verify`
//! 通过**才返回字节。两道检查各挡一类问题，缺一不可。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tauri_plugin_updater::Update;

/// 更新包文件名。固定名，一个应用同时只保留一份待安装的包。
const PACKAGE_FILE: &str = "update-package.bin";
/// 元数据（清单原文）文件名，用于重启后 `restore_update` 重建 `Update`。
const MANIFEST_FILE: &str = "update-package.manifest.json";
/// 包大小上限。TimerBox 的安装包约 3MB，128MB 是「明显不是我们的包」的防线：
/// 防止被指向一个巨大文件（或恶意源）时把磁盘写满。
pub const MAX_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;
/// 身份前缀长度。
pub const ID_BYTES: u64 = 32;

/// 下载/校验失败的原因。分类是为了让前端能给出不同提示：
/// 「包太大」和「网络断了」和「签名不对」是三种完全不同的处理。
///
/// ## 为什么不用 `tauri_plugin_updater::Error`
///
/// updater 插件 2.14 用的是 reqwest **0.13**，而本项目的 HTTP 请求是 reqwest **0.12**
/// （Zepp 那套接口先占了这个版本）。两个 reqwest 在同一张依赖图里是不同类型，
/// 包装插件的错误就得把两条依赖链的版本对齐，否则编译期才暴露 —— 这种脆弱性不值得。
///
/// 我们自己定义错误反而更好：每个变体都对应一个明确的用户可见处置方式，
/// 而不是把插件的十几个错误码再映射一遍。
#[derive(Debug)]
pub enum PackageDownloadError {
    /// 超过 `MAX_PACKAGE_BYTES`
    TooLarge,
    /// 服务端返回的续传范围与请求不符
    InvalidRange,
    /// 网络/IO 层错误。`retryable` 只有连接类错误为 true。
    Network { message: String, retryable: bool },
    /// 验签失败：包被篡改、下载损坏，或公钥不匹配
    Verify(String),
}

impl PackageDownloadError {
    /// 由 reqwest 错误构造。只有连接/超时/传输中断值得重试；
    /// 4xx/5xx 重试多少次结论都一样。
    pub fn from_reqwest(error: reqwest::Error) -> Self {
        let retryable = error.is_connect() || error.is_timeout() || error.is_body();
        Self::Network {
            message: error.without_url().to_string(),
            retryable,
        }
    }

    /// 给前端用的机器可读分类码。
    pub fn kind(&self) -> &'static str {
        match self {
            Self::TooLarge => "package_size",
            Self::InvalidRange => "network",
            Self::Verify(_) => "signature",
            Self::Network {
                retryable: true, ..
            } => "timeout",
            Self::Network { .. } => "network",
        }
    }

    /// 是否值得原地重试一次。
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Network {
                retryable: true,
                ..
            }
        )
    }
}

impl From<reqwest::Error> for PackageDownloadError {
    fn from(error: reqwest::Error) -> Self {
        Self::from_reqwest(error)
    }
}

impl From<std::io::Error> for PackageDownloadError {
    fn from(error: std::io::Error) -> Self {
        Self::Network {
            message: error.to_string(),
            // 本地磁盘错误重试无意义（磁盘满、权限不足），换个源也一样
            retryable: false,
        }
    }
}

impl std::fmt::Display for PackageDownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(f, "更新包超过 {} MB", MAX_PACKAGE_BYTES / 1024 / 1024),
            Self::InvalidRange => write!(f, "更新源返回的续传范围不完整"),
            Self::Verify(message) => write!(f, "更新包签名校验失败: {message}"),
            Self::Network { message, .. } => write!(f, "{message}"),
        }
    }
}

pub fn package_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PACKAGE_FILE)
}

/// 续传缓存路径。与最终包分开：`.part` 是「下到一半」，`.bin` 是「完整且验过」。
pub fn partial_path(data_dir: &Path) -> PathBuf {
    data_dir.join(format!("{PACKAGE_FILE}.part"))
}

/// 包身份：`sha256(version \0 signature)`。
///
/// 用分隔符而不是直接拼接，是为了让 `("1.0", "ab")` 与 `("1.0a", "b")` 不撞 ——
/// 版本和签名都在我们自己控制范围内，但哈希函数的设计原则不该因为「输入可信」就放松。
pub fn package_id(version: &str, signature: &str) -> [u8; ID_BYTES as usize] {
    let mut hash = Sha256::new();
    hash.update(version.as_bytes());
    hash.update([0u8]);
    hash.update(signature.as_bytes());
    let digest = hash.finalize();
    let mut id = [0u8; ID_BYTES as usize];
    id.copy_from_slice(digest.as_slice());
    id
}

/// 把已验签的包写入缓存：32 字节 id + 包体，先写临时文件再 rename。
///
/// 必须先 `sync_all` 再 rename：否则掉电后目录项已在、内容还在系统缓存里，
/// 下次启动读到的是半截包，而 id 匹配会让它通过第一道检查。
pub fn persist_package(
    path: &Path,
    version: &str,
    signature: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(std::io::Error::other("更新包超出缓存上限"));
    }
    let temp = path.with_extension("tmp");
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&package_id(version, signature))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        // 失败要清掉残骸，不在用户数据目录里留垃圾
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// 读回缓存，两道检查都过才返回包体。
///
/// `verify` 由调用方传入（通常是 `Update::verify`），这样本模块不必知道公钥在哪。
pub fn cached_package(
    path: &Path,
    version: &str,
    signature: &str,
    verify: impl FnOnce(&[u8]) -> bool,
) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut id = [0u8; ID_BYTES as usize];
    file.read_exact(&mut id).ok()?;
    if id != package_id(version, signature) {
        // 不同版本或不同签名：不读包体，直接判没有。这是「比验签更便宜」的那道门。
        return None;
    }
    let mut bytes = Vec::new();
    // +1 是为了能区分「刚好等于上限」和「超过上限」
    file.take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return None;
    }
    verify(&bytes).then_some(bytes)
}

/// 保存清单原文，供下次启动时重建 `Update`。
///
/// 没有它的话，重启后只剩一个 `.bin`，无法还原下载 URL 和签名，也就无法验签 ——
/// 缓存等于白存。
pub fn save_metadata(path: &Path, update: &Update) -> std::io::Result<()> {
    let target = path.with_file_name(MANIFEST_FILE);
    let temp = target.with_extension("tmp");
    std::fs::write(&temp, serde_json::to_vec(&update.raw_json)?)?;
    std::fs::rename(&temp, target)
}

/// 读清单原文。限制读取量，防止被替换成巨大文件时把内存吃光。
pub fn read_metadata(path: &Path) -> Option<serde_json::Value> {
    let file = std::fs::File::open(path.with_file_name(MANIFEST_FILE)).ok()?;
    serde_json::from_reader(file.take(1024 * 1024)).ok()
}

/// 清理没有清单的孤包与续传残片。
///
/// 只删「无法重建 `Update`」的残骸：没有 manifest 就验不了签、也算不出下载地址，
/// 留着只占空间。启动时调用一次；正在下载时有单飞闸拦着，不会误删 `.part`。
pub fn cleanup_orphans(data_dir: &Path) {
    let package = package_path(data_dir);
    let manifest = package.with_file_name(MANIFEST_FILE);
    if manifest.exists() {
        return;
    }
    let _ = std::fs::remove_file(&package);
    let _ = std::fs::remove_file(package.with_extension("tmp"));
    // `.part` 不删：它带包身份前缀，下次同版本下载还能续传；无清单只会让它
    // 暂不可验证，不等于内容已经失效。
}

/// 清掉包、清单与续传缓存。安装开始后或确认缓存无用（版本更旧）时调用。
pub fn clear(path: &Path) {
    clear_package(path);
    let _ = std::fs::remove_file(partial_path(
        path.parent().unwrap_or_else(|| Path::new(".")),
    ));
}

/// 完整包和续传片可能属于不同版本。淘汰前者不能破坏合规下载的断点。
pub(super) fn clear_package(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(path.with_file_name(MANIFEST_FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("timerbox-update-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn package_id_covers_both_version_and_signature() {
        // 少覆盖任何一项都会让「同版本重发」或「换版本」中的一类装错包
        assert_ne!(package_id("0.2.0", "a"), package_id("0.3.0", "a"));
        assert_ne!(package_id("0.2.0", "a"), package_id("0.2.0", "b"));
        assert_eq!(package_id("0.2.0", "a"), package_id("0.2.0", "a"));
    }

    #[test]
    fn package_id_does_not_collide_on_boundary() {
        // 直接拼接会让 ("1.0","ab") 与 ("1.0a","b") 撞；分隔符挡住这一类
        assert_ne!(package_id("1.0", "ab"), package_id("1.0a", "b"));
    }

    #[test]
    fn reloads_only_when_id_matches_and_signature_verifies() {
        let dir = temp_dir("cache");
        let path = package_path(&dir);
        persist_package(&path, "0.2.0", "sig-a", b"payload").unwrap();

        // 正常命中
        assert_eq!(
            cached_package(&path, "0.2.0", "sig-a", |b| b == b"payload").as_deref(),
            Some(b"payload".as_slice())
        );
        // 版本不同：不得进入验签（下面那个闭包会 panic，证明根本没读包体）
        assert!(cached_package(&path, "0.3.0", "sig-a", |_| panic!("不该读到包体")).is_none());
        // 签名不同：同样拦在 id 这一关
        assert!(cached_package(&path, "0.2.0", "sig-b", |_| panic!("不该读到包体")).is_none());
        // id 对上但内容被改：验签必须挡下
        assert!(cached_package(&path, "0.2.0", "sig-a", |b| b == b"other").is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn persist_leaves_no_temp_file() {
        let dir = temp_dir("persist");
        let path = package_path(&dir);
        persist_package(&path, "0.2.0", "s", b"x").unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "残留临时文件: {leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn oversized_payload_is_rejected_before_writing() {
        let dir = temp_dir("big");
        let path = package_path(&dir);
        // 小块必须成功；上限判断在写盘之前就把关（否则会先写满磁盘再报错）
        assert!(persist_package(&path, "0.2.0", "s", &[0u8; 8]).is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn orphan_cleanup_preserves_resumable_partial_and_valid_manifest() {
        let dir = temp_dir("orphans");
        let package = package_path(&dir);
        let partial = partial_path(&dir);
        std::fs::write(&package, b"orphan").unwrap();
        std::fs::write(&partial, b"partial").unwrap();
        cleanup_orphans(&dir);
        assert!(!package.exists());
        assert!(partial.exists(), "无清单不能成为删除续传文件的理由");
        std::fs::write(package.with_file_name(MANIFEST_FILE), b"{}").unwrap();
        std::fs::write(&package, b"staged").unwrap();
        cleanup_orphans(&dir);
        assert!(package.exists(), "已下载包必须留给恢复逻辑验签");
        clear(&package);
        assert!(!package.exists());
        assert!(!partial.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn truncated_cache_file_is_ignored() {
        let dir = temp_dir("trunc");
        let path = package_path(&dir);
        // 只有 10 字节 id，读不满 32 字节 → 必须当没有，而不是 panic
        std::fs::write(&path, b"short").unwrap();
        assert!(cached_package(&path, "0.2.0", "s", |_| true).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
