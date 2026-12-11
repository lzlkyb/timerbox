//! 华米登录请求的 AES-CBC 加密。
//! 密钥与 IV 来自上游项目，是华米 App 内置的固定值。

use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use anyhow::Result;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

const HM_KEY: &[u8; 16] = b"xeNtBVqzDc6tuNTh";
const HM_IV: &[u8; 16] = b"MAAAYAAAAAAAAABg";

/// 用固定 IV 做 AES-128-CBC + PKCS#7 加密，返回密文字节。
pub fn encrypt_login(plain: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes128CbcEnc::new(HM_KEY.into(), HM_IV.into());
    let mut buf = vec![0u8; plain.len() + 16];
    let n = cipher
        .encrypt_padded_b2b_mut::<Pkcs7>(plain, &mut buf)
        .map_err(|e| anyhow::anyhow!("AES 加密失败: {:?}", e))?
        .len();
    buf.truncate(n);
    Ok(buf)
}
