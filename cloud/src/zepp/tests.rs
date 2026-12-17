use super::*;

#[test]
fn step_range_matches_the_desktop_rule() {
    let (lo, hi) = step_range(30_000, 25_000, 600);
    assert!(lo <= hi);
    let (_, hi) = step_range(18_000, 25_000, 0);
    assert!(hi >= 10_800, "0.6 下限失效会让写入不到一万步");
}

#[test]
fn template_anchors_are_all_replaced() {
    let json = build_data_json(20_261, "AABBCCDDEEFF0011", "2026-12-12");
    assert!(!json.contains(FAKE_DEVICE_ID));
    assert!(json.contains("AABBCCDDEEFF0011"));
    assert!(json.contains("ttl%5C%22%3A20261%2C%5C%22dis"));
    assert!(json.contains("date%22%3A%222026-12-12%22%2C%22data"));
}

#[test]
fn fake_device_id_is_refused() {
    assert!(
        pick_device(&json!({"code": 1, "data": [{"device_type": 0, "deviceid": FAKE_DEVICE_ID}]}))
            .is_err()
    );
    assert!(
        pick_device(&json!({"code": 1, "data": []}))
            .unwrap()
            .is_none()
    );
    assert!(pick_device(&json!({"code": 0, "message": "x"})).is_err());
}

#[test]
fn virtual_device_is_derived_from_user_id() {
    // 与桌面端同一算法：md5("42") = a1d0c6e83f027327d8461063f4ac58a6
    let (id, mac) = virtual_device_for("42");
    assert_eq!(id, "DAA1D0C6E83F0273");
    assert_eq!(mac, "A1:D0:C6:E8:3F:02");
    assert_eq!(virtual_device_for("42"), (id.clone(), mac.clone()));
    // 带引号的旧写法视为同一个用户，不能派生出另一个设备 ID
    assert_eq!(virtual_device_for("\"42\""), (id, mac));
}

#[test]
fn login_encryption_matches_the_fixed_constants() {
    // 与桌面端同一组密钥/IV，同一段明文必须得到同一串密文
    let ct = encrypt_login(b"a=1&b=2").unwrap();
    use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    type Enc = cbc::Encryptor<aes::Aes128>;
    let mut buf = vec![0u8; 16];
    let n = Enc::new(b"xeNtBVqzDc6tuNTh".into(), b"MAAAYAAAAAAAAABg".into())
        .encrypt_padded_b2b_mut::<Pkcs7>(b"a=1&b=2", &mut buf)
        .unwrap()
        .len();
    assert_eq!(ct, buf[..n].to_vec());
}
