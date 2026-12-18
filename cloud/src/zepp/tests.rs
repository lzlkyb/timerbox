use super::*;

#[test]
fn step_range_matches_the_desktop_rule() {
    let (lo, hi) = step_range(30_000, 25_000, 600);
    assert!(lo <= hi);
    let (_, hi) = step_range(18_000, 25_000, 0);
    assert!(hi >= 10_800, "0.6 下限失效会让写入不到一万步");
}

#[test]
fn legacy_payload_keeps_the_old_defaults() {
    use strategy::{StepMode, StepSettings};
    // 旧客户端只传 min_step/max_step/verify/auto_bind
    let s = settings_from_payload(&json!({
        "username": "a@b.c", "password": "pw",
        "min_step": 18000, "max_step": 25000, "verify": true, "auto_bind": true
    }));
    assert_eq!(s, StepSettings::default());
    assert_eq!(s.step_mode, StepMode::Range);
    // 连这四项都没有（更旧的）也按默认
    assert_eq!(settings_from_payload(&json!({})), StepSettings::default());
}

#[test]
fn broken_optional_fields_fall_back_instead_of_rejecting_the_credential() {
    let s = settings_from_payload(&json!({
        "min_step": 10000, "max_step": 12000,
        "step_mode": "not-a-mode",
        "daily_cap": "x",
        "segments": "oops",
        "verify": false
    }));
    assert_eq!((s.min_step, s.max_step), (10_000, 12_000));
    assert_eq!(s.step_mode, strategy::StepMode::Range, "坏模式回落默认");
    assert_eq!(s.daily_cap, 0);
    assert!(s.segments.is_empty());
    assert!(!s.verify);
}

#[test]
fn extended_settings_are_parsed_and_sanitized() {
    let s = settings_from_payload(&json!({
        "step_mode": "incremental",
        "daily_goal": 20000,
        "daily_cap": 9999999,
        "ramp_floor_pct": 150,
        "ramp_end": "24:00",
        "min_gap_mins": 9999,
        "readback_retries": 0,
        "device_id": " da:aa:bb ",
        "verify": false
    }));
    assert_eq!(s.step_mode, strategy::StepMode::Incremental);
    assert_eq!(s.daily_goal, 20_000);
    assert_eq!(s.daily_cap, 100_000, "超上限被夹回");
    assert_eq!(s.ramp_floor_pct, 100);
    assert_eq!(s.ramp_end, "22:00", "非法截止时刻回落默认");
    assert_eq!(s.min_gap_mins, 720);
    assert_eq!(s.readback_retries, 1);
    assert_eq!(s.device_id, "DAAABB");
    assert!(s.verify, "每日递增必须回读");
}

#[test]
fn specified_device_is_used_and_missing_one_fails_without_fallback() {
    let body = json!({"code": 1, "data": [
        {"device_type": 0, "deviceid": "aa:bb:cc:dd:ee:ff:11", "displayName": "手环"},
        {"device_type": 1, "deviceid": "11:22:33:44:55:66:77", "displayName": "体脂秤"}
    ]});
    let picked = pick_device_for(&body, "11223344556677").unwrap().unwrap();
    assert_eq!(picked.1, "体脂秤");
    let err = pick_device_for(&body, "DEADBEEF").unwrap_err().to_string();
    assert!(err.contains("指定设备 DEADBEEF 不在已绑定列表"), "{err}");
    // 空 desired 仍按旧规则取 device_type==0 的第一台
    assert_eq!(
        pick_device_for(&body, "").unwrap().unwrap().0,
        "AABBCCDDEEFF11"
    );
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
