use super::*;

fn n() -> Notification {
    Notification {
        id: "n1".into(),
        tenant_id: 1,
        level: "alert".into(),
        dedup: "d".into(),
        title: "云端执行失败：刷步".into(),
        body: "回读对不上".into(),
        status: "queued".into(),
        attempts: 0,
        next_at: 0,
        created_at: 0,
        sent_at: None,
        last_error: String::new(),
    }
}

fn quiet(start: &str, end: &str) -> ChannelConfig {
    ChannelConfig {
        quiet_start: start.into(),
        quiet_end: end.into(),
        ..Default::default()
    }
}

#[test]
fn quiet_hours_hold_until_they_end() {
    // 23:00 → 08:00 跨午夜
    assert_eq!(quiet_hold(&quiet("23:00", "08:00"), 23 * 60 + 30), 510 * 60);
    assert_eq!(quiet_hold(&quiet("23:00", "08:00"), 3 * 60), 5 * 60 * 60);
    assert_eq!(quiet_hold(&quiet("23:00", "08:00"), 12 * 60), 0);
    // 同一天内
    assert_eq!(quiet_hold(&quiet("12:00", "14:00"), 13 * 60), 3600);
    assert_eq!(quiet_hold(&quiet("12:00", "14:00"), 15 * 60), 0);
    // 没设免打扰
    assert_eq!(quiet_hold(&ChannelConfig::default(), 0), 0);
}

#[test]
fn webhook_bodies_match_each_platform() {
    let mut cfg = ChannelConfig {
        format: "wecom".into(),
        ..Default::default()
    };
    assert_eq!(webhook_body(&cfg, &n())["msgtype"], "text");
    cfg.format = "feishu".into();
    assert_eq!(webhook_body(&cfg, &n())["msg_type"], "text");
    cfg.format = "generic".into();
    assert!(webhook_body(&cfg, &n())["title"].is_string());
}

#[test]
fn smtp_message_is_well_formed() {
    let cfg = ChannelConfig {
        from: "TimerBox <noreply@example.com>".into(),
        to: "owner@example.com".into(),
        ..Default::default()
    };
    let msg = build_message(&cfg, &n()).unwrap();
    // 能构造出可投递的 Message 即说明主题与地址都合法
    // 用桩 transport 走一遍发送路径，确认 Message 能被序列化投递
    let stub = lettre::transport::stub::StubTransport::new_ok();
    assert!(Transport::send(&stub, &msg).is_ok());
}

#[test]
fn validation_rejects_bad_input() {
    let mut cfg = ChannelConfig {
        url: "javascript:alert(1)".into(),
        ..Default::default()
    };
    assert!(validate(KIND_WEBHOOK, &cfg).is_err());
    cfg.url = "https://example.com/hook".into();
    cfg.format = "slack".into();
    assert!(validate(KIND_WEBHOOK, &cfg).is_err());
    cfg.format = "generic".into();
    cfg.quiet_start = "23:00".into();
    assert!(validate(KIND_WEBHOOK, &cfg).is_err(), "只填一半免打扰");
    cfg.quiet_end = "08:00".into();
    assert!(validate(KIND_WEBHOOK, &cfg).is_ok());
}
