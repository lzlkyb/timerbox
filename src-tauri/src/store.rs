//! 本地加密存储：账号密码、token 缓存、云端连接状态落盘前加密。
//!
//! 新写入统一用 AES-256-GCM，密钥是首次运行时随机生成、存在系统凭据库
//! （[`crate::vault`]，Windows 凭据管理器 / macOS 钥匙串）里的「设备本地密钥」。
//! 密钥不再随二进制分发：只拿到 `*.dat` 文件的人解不开内容。
//!
//! 旧版本写下的 AES-128-CBC 文件仍能读（[`decrypt`] 按前缀自动识别），
//! 下次保存时升级成新格式。旧密钥 `APP_KEY` 只为兼容存量文件保留，
//! 不再用于任何新数据。系统凭据库不可用时，新数据不落盘；旧格式只用于解密和迁移。

#[cfg(test)]
use aes::cipher::BlockEncryptMut;
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Result, anyhow};
use base64::Engine;
use rand::RngCore;
use std::sync::OnceLock;

#[cfg(test)]
type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

/// 旧版本（AES-128-CBC）的密钥。**不要改这个值**：改了等于把磁盘上还没
/// 升级的密码/token 全部变成解不开的乱码（`config.dat` 会被判为损坏而隔离）。
/// 字符串里保留 "stepbot" 是历史遗留——它是密钥材料，不是品牌名。
const APP_KEY: &[u8; 16] = b"stepbot_local_k1";

/// 新格式前缀。旧格式是纯 base64，不含冒号，不会撞上。
const V2_PREFIX: &str = "v2:";

/// 系统凭据库里设备本地密钥的条目。
const VAULT_SERVICE: &str = "TimerBox.Vault";
const VAULT_ID: &str = "local-data-key";

static LOCAL_KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();

/// 取设备本地密钥；凭据库不可用时拒绝写入新凭据。
fn local_key() -> Option<[u8; 32]> {
    *LOCAL_KEY.get_or_init(|| match load_or_create_key() {
        Ok(key) => Some(key),
        Err(e) => {
            log::warn!("系统凭据库不可用，本地数据无法安全保存: {e}");
            None
        }
    })
}

fn load_or_create_key() -> Result<[u8; 32], String> {
    if let Some(saved) = crate::vault::get(VAULT_SERVICE, VAULT_ID)? {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(saved.trim())
            .map_err(|_| "系统凭据库里的本地密钥格式损坏".to_string())?;
        return raw
            .try_into()
            .map_err(|_| "系统凭据库里的本地密钥长度不对".to_string());
    }
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    let encoded = base64::engine::general_purpose::STANDARD.encode(key);
    crate::vault::set(VAULT_SERVICE, VAULT_ID, &encoded)?;
    Ok(key)
}

/// 明文 -> `v2:` + base64(12 字节 nonce || AES-256-GCM 密文与 tag)。
///
/// 系统凭据库不可用时拒绝保存，避免继续生成可被固定密钥解开的新密文。
pub fn encrypt(plain: &[u8]) -> Result<String> {
    let key = local_key().ok_or_else(|| anyhow!("系统凭据库不可用，无法安全保存本地数据"))?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow!("本地密钥初始化失败"))?;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), plain)
        .map_err(|_| anyhow!("加密失败"))?;
    let mut out = Vec::with_capacity(nonce.len() + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(format!(
        "{V2_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(out)
    ))
}

/// 解密新格式或旧 CBC 格式；两种都不匹配时返回错误。
pub fn decrypt(text: &str) -> Result<Vec<u8>> {
    let text = text.trim();
    if let Some(body) = text.strip_prefix(V2_PREFIX) {
        return decrypt_v2(body);
    }
    decrypt_legacy(text)
}

fn decrypt_v2(body: &str) -> Result<Vec<u8>> {
    let key = local_key().ok_or_else(|| {
        anyhow!("系统凭据库不可用，无法解开本地加密数据（请确认系统凭据管理器可访问）")
    })?;
    let raw = base64::engine::general_purpose::STANDARD.decode(body.trim())?;
    if raw.len() < 12 + 16 {
        return Err(anyhow!("密文长度不足"));
    }
    let (nonce, ct) = raw.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow!("本地密钥初始化失败"))?;
    cipher
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|_| anyhow!("解密失败（密钥或文件损坏）"))
}

/// 旧格式：base64(IV || 密文)，AES-128-CBC + PKCS7，无认证。
#[cfg(test)]
fn encrypt_legacy(plain: &[u8]) -> Result<String> {
    let mut iv = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut iv);
    let cipher = Aes128CbcEnc::new(APP_KEY.into(), (&iv).into());
    let mut buf = vec![0u8; plain.len() + 16];
    let n = cipher
        .encrypt_padded_b2b_mut::<Pkcs7>(plain, &mut buf)
        .map_err(|e| anyhow!("加密失败: {:?}", e))?
        .len();
    buf.truncate(n);
    let mut out = iv.to_vec();
    out.extend_from_slice(&buf);
    Ok(base64::engine::general_purpose::STANDARD.encode(out))
}

fn decrypt_legacy(text: &str) -> Result<Vec<u8>> {
    let raw = base64::engine::general_purpose::STANDARD.decode(text.trim())?;
    if raw.len() < 32 {
        return Err(anyhow!("密文长度不足"));
    }
    let (iv, ct) = raw.split_at(16);
    let cipher = Aes128CbcDec::new(APP_KEY.into(), iv.into());
    let mut buf = vec![0u8; ct.len()];
    let n = cipher
        .decrypt_padded_b2b_mut::<Pkcs7>(ct, &mut buf)
        .map_err(|e| anyhow!("解密失败（密钥或文件损坏）: {:?}", e))?
        .len();
    buf.truncate(n);
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let plain = b"hello timerbox \xe4\xb8\xad\xe6\x96\x87";
        let enc = encrypt(plain).unwrap();
        assert_ne!(enc.as_bytes(), plain);
        assert_eq!(decrypt(&enc).unwrap(), plain);
    }

    #[test]
    fn random_iv_each_time() {
        let a = encrypt(b"same").unwrap();
        let b = encrypt(b"same").unwrap();
        assert_ne!(a, b, "每次加密 IV 应不同");
        assert_eq!(decrypt(&a).unwrap(), decrypt(&b).unwrap());
    }

    #[test]
    fn new_data_uses_authenticated_format() {
        let enc = encrypt(b"payload").unwrap();
        assert!(
            enc.starts_with(V2_PREFIX),
            "新数据应使用 AES-GCM 格式: {enc}"
        );
        // 认证加密：改一个字节就必须拒绝，不能解出垃圾明文
        let mut raw = base64::engine::general_purpose::STANDARD
            .decode(enc.trim_start_matches(V2_PREFIX))
            .unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = format!(
            "{V2_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(raw)
        );
        assert!(decrypt(&tampered).is_err(), "篡改过的密文必须解不开");
    }

    #[test]
    fn legacy_cbc_ciphertext_is_still_readable() {
        let legacy = encrypt_legacy(b"old data").unwrap();
        assert!(!legacy.starts_with(V2_PREFIX));
        assert_eq!(decrypt(&legacy).unwrap(), b"old data");
        assert_eq!(decrypt_legacy(&legacy).unwrap(), b"old data");
    }
}
