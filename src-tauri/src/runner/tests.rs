use super::*;

/// 一条任务只跑它绑定的那个账号：绑定不存在或已停用时不执行任何账号，也不联网。
#[test]
fn run_bound_only_runs_the_bound_enabled_account() {
    let dir = std::env::temp_dir().join(format!("timerbox_runbound_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = AppConfig {
        accounts: vec![
            Account {
                id: "acc-on".into(),
                user: "on@example.com".into(),
                password: "pw".into(),
                enabled: true,
            },
            Account {
                id: "acc-off".into(),
                user: "off@example.com".into(),
                password: "pw".into(),
                enabled: false,
            },
        ],
        ..AppConfig::default()
    };
    let p = StepParams::new(
        StepSettings {
            min_step: 100,
            max_step: 200,
            verify: false,
            ..Default::default()
        },
        "task-1",
        vec![],
    );
    assert!(run_bound(&cfg, "acc-off", &p, &dir).is_empty());
    assert!(run_bound(&cfg, "acc-gone", &p, &dir).is_empty());
    assert!(run_bound(&cfg, "", &p, &dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

fn settled(readback: Option<Readback>) -> AccountResult {
    after_submit(
        "138***8000",
        Instant::now(),
        8_000,
        "小米手环",
        false,
        readback,
        "",
    )
}

#[test]
fn without_verification_the_interface_answer_is_final() {
    let r = settled(None);
    assert!(r.success);
    assert_eq!(r.cloud_step, None, "没回读就不该有云端值");
}

#[test]
fn a_matching_readback_passes() {
    let r = settled(Some(Readback::Matched));
    assert!(r.success);
    assert_eq!(r.cloud_step, Some(8_000));
}

#[test]
fn a_write_the_readback_disagrees_with_fails() {
    // 接口回 200 不算数：对不上就是没写对，不能带着一句「可能被其他源覆盖」算成功
    let r = settled(Some(Readback::Mismatch(3_000)));
    assert!(!r.success);
    assert_eq!(r.step, Some(8_000), "写入值要留着，用户得知道差了多少");
    assert_eq!(r.cloud_step, Some(3_000));
    assert!(r.message.contains("回读为 3000 步"));
}

#[test]
fn a_write_that_cannot_be_read_back_fails() {
    let r = settled(Some(Readback::Unreadable("请求超时".into())));
    assert!(!r.success, "没能确认的写入不能报成功");
    assert_eq!(r.cloud_step, None);
    assert!(r.message.contains("无法确认"));
}

#[test]
fn judge_compares_the_cloud_total_with_what_was_written() {
    assert_eq!(judge(Ok(Some(8_000)), 8_000), Readback::Matched);
    assert_eq!(judge(Ok(Some(3_000)), 8_000), Readback::Mismatch(3_000));
    assert_eq!(
        judge(Ok(None), 8_000),
        Readback::Unreadable("云端没有返回当日数据".into())
    );
    assert!(matches!(
        judge(Err(anyhow::anyhow!("超时")), 8_000),
        Readback::Unreadable(_)
    ));
}

#[test]
fn a_readback_that_matches_right_away_passes() {
    let mut reads = 0;
    let r = read_back(READBACK_ATTEMPTS, Duration::ZERO, || {
        reads += 1;
        Readback::Matched
    });
    assert_eq!(r, Readback::Matched);
    assert_eq!(reads, 1, "对上了就不再读");
}

#[test]
fn a_slow_cloud_summary_is_waited_for_not_failed() {
    // 写完立刻读会读到写入前的旧值：等一拍再读，别把这种误报成失败
    let mut reads = 0;
    let r = read_back(READBACK_ATTEMPTS, Duration::ZERO, || {
        reads += 1;
        match reads {
            1 => Readback::Mismatch(3_000),
            _ => Readback::Matched,
        }
    });
    assert_eq!(r, Readback::Matched);
    assert_eq!(reads, 2);
}

#[test]
fn a_readback_that_never_matches_is_a_mismatch() {
    let mut reads = 0;
    let r = read_back(READBACK_ATTEMPTS, Duration::ZERO, || {
        reads += 1;
        Readback::Mismatch(3_000)
    });
    assert_eq!(r, Readback::Mismatch(3_000));
    assert_eq!(reads, READBACK_ATTEMPTS);
}

#[test]
fn readback_attempts_and_interval_come_from_settings() {
    let p = StepParams::new(
        StepSettings {
            readback_retries: 5,
            readback_interval_secs: 2,
            ..Default::default()
        },
        "t",
        vec![],
    );
    let (attempts, delay) = readback_times(&p);
    assert_eq!(attempts, 5);
    assert_eq!(delay, Duration::from_secs(2));
    // 非法值夹回范围
    let p = StepParams::new(
        StepSettings {
            readback_retries: 0,
            readback_interval_secs: 99,
            ..Default::default()
        },
        "t",
        vec![],
    );
    let (attempts, delay) = readback_times(&p);
    assert_eq!(attempts, 1);
    assert_eq!(delay, Duration::from_secs(10));
}

/// 首次自动绑定虚拟设备：成功回执要明确说出来，用户才知道为什么新账号这次能同步。
#[test]
fn auto_bound_device_is_called_out_in_the_message() {
    let account = Account {
        id: "acc-1".into(),
        user: "new@example.com".into(),
        password: "pw".into(),
        enabled: true,
    };
    let dev = device::Device {
        device_id: "DAA1D0C6E83F0273".into(),
        display_name: "小米手环 2".into(),
        device_type: 0,
    };
    let mut tokens = TokenMap::new();
    let p = StepParams::new(
        StepSettings {
            min_step: 100,
            max_step: 200,
            verify: false,
            ..Default::default()
        },
        "task-1",
        vec![],
    );
    let r = submitted(
        Written {
            account: &account,
            step: 150,
            reading: StepReading {
                business_day: "2026-12-17".into(),
                ..Default::default()
            },
            app_token: "t",
            user_id: "42",
            dev: &dev,
            from_cache: false,
            auto_bound: true,
            note: "",
        },
        &p,
        &mut tokens,
        Instant::now(),
    );
    assert!(r.success, "{}", r.message);
    assert!(
        r.message.contains("已自动绑定测试设备"),
        "实际：{}",
        r.message
    );
    // 账号缓存记的是虚拟设备的 ID 与名称，后续直接用
    let cached = tokens.get("new@example.com").unwrap();
    assert_eq!(cached.device_id, "DAA1D0C6E83F0273");
    assert_eq!(cached.device_name, "小米手环 2");
}
