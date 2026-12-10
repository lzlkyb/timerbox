//! 本地加密存储：账号密码、token 缓存 AES-128-CBC + 每次随机 IV，base64 落盘。
//! 定位是「不明文落盘」的本地自用保护，不是强安全边界；密钥随二进制分发。
//! 若将来需要 DPAPI 级保护，替换 encrypt/decrypt 两个函数即可，上层无需改动。

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use anyhow::{anyhow, Result};
use base64::Engine;
use rand::RngCore;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

/// 加密密钥。**不要改这个值**：改了等于把磁盘上已存的密码/token 全部变成
/// 解不开的乱码（`config.dat` 会被判为损坏而隔离，账号丢失）。
/// 字符串里保留 "stepbot" 是历史遗留——它是密钥材料，不是品牌名，
/// 改名时不需要（也绝不能）跟着改。
const APP_KEY: &[u8; 16] = b"stepbot_local_k1";

/// 明文 -> base64(IV || 密文)
pub fn encrypt(plain: &[u8]) -> Result<String> {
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

/// base64(IV || 密文) -> 明文
pub fn decrypt(text: &str) -> Result<Vec<u8>> {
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
}
