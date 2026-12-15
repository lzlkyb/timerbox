//! 密钥分层：一把主密钥，每个租户派生一把数据密钥。
//!
//! 主密钥只放在宿主机的密钥文件里（容器内 `/run/secrets/master.key`），
//! 数据库被拿走也解不开凭据。主密钥轮换时只需重包各租户的 DEK，
//! 不用重新加密所有凭据（凭据行上有 key_version）。

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use anyhow::{Context, Result, bail};
use hkdf::Hkdf;
use rand::{RngCore, rngs::OsRng};
use sha2::Sha256;
use std::path::Path;

use crate::models::TenantId;

const NONCE_LEN: usize = 12;
const HKDF_SALT: &[u8] = b"timerbox-cloud-v1";

#[derive(Clone)]
pub struct Keyring {
    master: [u8; 32],
}

impl Keyring {
    pub fn new(master: [u8; 32]) -> Self {
        Self { master }
    }

    /// 开发/测试用：随机主密钥，只活在进程里。
    pub fn random() -> Self {
        let mut master = [0u8; 32];
        OsRng.fill_bytes(&mut master);
        Self { master }
    }

    /// 读密钥文件。接受 32 字节原始内容、64 位十六进制（可带换行）或 base64。
    pub fn from_path(path: &Path) -> Result<Self> {
        let raw =
            std::fs::read(path).with_context(|| format!("读不到主密钥文件 {}", path.display()))?;
        let bytes = parse_key(&raw).with_context(|| {
            format!(
                "{} 不是有效的 32 字节密钥（支持原始内容 / 64 位十六进制 / base64）",
                path.display()
            )
        })?;
        Ok(Self { master: bytes })
    }

    /// 租户数据密钥（第 1 版）：HKDF-SHA256(master, salt, info="tenant:<id>")。
    pub fn tenant_key(&self, tenant: TenantId) -> Result<[u8; 32]> {
        self.tenant_key_version(tenant, 1)
    }

    /// 指定版本的租户密钥。第 2 版起 info 里带版本号，轮换后新旧密文互不相通。
    pub fn tenant_key_version(&self, tenant: TenantId, version: i64) -> Result<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), &self.master);
        let info = if version <= 1 {
            format!("tenant:{}", tenant.0)
        } else {
            format!("tenant:{}:v{version}", tenant.0)
        };
        let mut okm = [0u8; 32];
        hk.expand(info.as_bytes(), &mut okm)
            .map_err(|_| anyhow::anyhow!("派生租户密钥失败"))?;
        Ok(okm)
    }

    /// 封装：`nonce(12) || ciphertext`。`aad` 用来绑定用途（比如 `newapi-token:<站点>`），
    /// 密文被挪到别的用途上会解开失败。
    pub fn seal(&self, tenant: TenantId, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        let key = self.tenant_key(tenant)?;
        seal_with(&key, aad, plaintext)
    }

    pub fn open(&self, tenant: TenantId, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
        self.open_at(tenant, 1, aad, sealed)
    }

    pub fn seal_at(
        &self,
        tenant: TenantId,
        version: i64,
        aad: &[u8],
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let key = self.tenant_key_version(tenant, version)?;
        seal_with(&key, aad, plaintext)
    }

    pub fn open_at(
        &self,
        tenant: TenantId,
        version: i64,
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>> {
        if sealed.len() <= NONCE_LEN {
            bail!("密文太短");
        }
        let key = self.tenant_key_version(tenant, version)?;
        let cipher =
            Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow::anyhow!("密钥长度不对"))?;
        let (nonce, ct) = sealed.split_at(NONCE_LEN);
        cipher
            .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad })
            .map_err(|_| anyhow::anyhow!("解密失败（密钥或密文不对）"))
    }

    /// 指纹用的密钥：与租户数据密钥分开派生，且**不带版本号** ——
    /// 主密钥轮换后指纹不该跟着变，否则界面上一眼认不出还是同一份凭据。
    fn fingerprint_key(&self, tenant: TenantId) -> Result<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), &self.master);
        let mut okm = [0u8; 32];
        hk.expand(format!("fingerprint:{}", tenant.0).as_bytes(), &mut okm)
            .map_err(|_| anyhow::anyhow!("派生指纹密钥失败"))?;
        Ok(okm)
    }

    /// 凭据指纹：只给人眼核对，8 位十六进制。
    ///
    /// 用租户密钥做 HMAC，而不是对明文做哈希：库被拿走时，无盐哈希对弱密码
    /// （站点密码之类）是现成的离线比对面；HMAC 的密钥不在库里。
    /// 同一个明文在不同租户下指纹不同，也挡住了跨租户的「这份是不是同一个密码」。
    pub fn fingerprint(&self, tenant: TenantId, plaintext: &[u8]) -> Result<String> {
        Ok(self.account_digest(tenant, plaintext)?[..8].to_owned())
    }

    // 领取登记要区分不同账号，不能用界面展示的 32 位短指纹去重。
    pub(crate) fn account_digest(&self, tenant: TenantId, plaintext: &[u8]) -> Result<String> {
        use hmac::{Hmac, Mac};
        let key = self.fingerprint_key(tenant)?;
        // 模块里还导入了 aes_gcm 的 KeyInit，同名方法会撞车，这里写全限定名
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key)
            .map_err(|_| anyhow::anyhow!("指纹密钥长度不对"))?;
        mac.update(plaintext);
        Ok(hex::encode(mac.finalize().into_bytes()))
    }
}

fn seal_with(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow::anyhow!("密钥长度不对"))?;
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("加密失败"))?;
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn parse_key(raw: &[u8]) -> Result<[u8; 32]> {
    if raw.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(raw);
        return Ok(out);
    }
    let text = String::from_utf8_lossy(raw);
    let text = text.trim();
    if text.len() == 64
        && let Ok(bytes) = hex::decode(text)
    {
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        return Ok(out);
    }
    use base64::Engine;
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(text)
        && bytes.len() == 32
    {
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        return Ok(out);
    }
    bail!("无法解析主密钥")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> Keyring {
        Keyring::new([7u8; 32])
    }

    #[test]
    fn roundtrip_and_fingerprint() {
        let k = ring();
        let t = TenantId(1);
        let sealed = k.seal(t, b"newapi-token:x", b"secret-token").unwrap();
        assert_ne!(sealed, b"secret-token");
        assert_eq!(
            k.open(t, b"newapi-token:x", &sealed).unwrap(),
            b"secret-token"
        );
        let fp = k.fingerprint(t, b"secret-token").unwrap();
        assert_eq!(fp.len(), 8);
        assert_eq!(
            fp,
            k.fingerprint(t, b"secret-token").unwrap(),
            "同一份凭据的指纹要稳定"
        );
        assert_ne!(
            fp,
            k.fingerprint(t, b"secret-tokeN").unwrap(),
            "改一个字符指纹就该变"
        );
    }

    /// 指纹带租户密钥：同一个明文在两个租户下指纹不同 ——
    /// 库被拿走也没法跨租户比对「这两份是不是同一个密码」。
    #[test]
    fn fingerprints_are_keyed_per_tenant() {
        let k = ring();
        let a = k.fingerprint(TenantId(1), b"same-password").unwrap();
        let b = k.fingerprint(TenantId(2), b"same-password").unwrap();
        assert_ne!(a, b);
    }

    /// 轮换换的是数据密钥的版本，指纹不跟着变。
    #[test]
    fn rotation_does_not_change_the_fingerprint() {
        let k = ring();
        let t = TenantId(5);
        let before = k.fingerprint(t, b"x").unwrap();
        // 第 2 版的密文用新版本密钥才打得开，但指纹仍走那把不带版本的指纹密钥
        let v2 = k.seal_at(t, 2, b"x", b"x").unwrap();
        assert!(k.open_at(t, 2, b"x", &v2).is_ok());
        assert_eq!(k.fingerprint(t, b"x").unwrap(), before);
    }

    /// 每个租户一把密钥：A 的密文 B 解不开。
    #[test]
    fn a_tenant_cannot_open_another_tenants_ciphertext() {
        let k = ring();
        let sealed = k.seal(TenantId(1), b"zepp", b"pw").unwrap();
        assert!(k.open(TenantId(2), b"zepp", &sealed).is_err());
    }

    /// 用途（aad）也参与校验：密文挪到别的用途上同样解不开。
    #[test]
    fn aad_binds_the_ciphertext_to_its_purpose() {
        let k = ring();
        let sealed = k.seal(TenantId(1), b"newapi-token", b"x").unwrap();
        assert!(k.open(TenantId(1), b"zepp-password", &sealed).is_err());
    }

    /// 同样的明文每次封装结果不同（随机 nonce），篡改一个字节就解不开。
    #[test]
    fn ciphertext_is_randomized_and_tamper_evident() {
        let k = ring();
        let t = TenantId(3);
        let a = k.seal(t, b"x", b"same").unwrap();
        let b = k.seal(t, b"x", b"same").unwrap();
        assert_ne!(a, b);

        let mut bad = a.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0x01;
        assert!(k.open(t, b"x", &bad).is_err());
    }

    /// 轮换后的密文用旧版本打不开，新版本能打开；版本 1 与不带版本号的旧密文兼容。
    #[test]
    fn key_versions_are_isolated() {
        let k = ring();
        let t = TenantId(5);
        let v2 = k.seal_at(t, 2, b"x", b"secret").unwrap();
        assert!(k.open(t, b"x", &v2).is_err());
        assert_eq!(k.open_at(t, 2, b"x", &v2).unwrap(), b"secret");
        let v1 = k.seal(t, b"x", b"old").unwrap();
        assert_eq!(k.open_at(t, 1, b"x", &v1).unwrap(), b"old");
    }

    #[test]
    fn key_file_accepts_raw_hex_and_base64() {
        let raw = [9u8; 32];
        assert_eq!(parse_key(&raw).unwrap(), raw);
        assert_eq!(parse_key(hex::encode(raw).as_bytes()).unwrap(), raw);
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        assert_eq!(parse_key(b64.as_bytes()).unwrap(), raw);
        assert!(parse_key(b"short").is_err());
    }
}
