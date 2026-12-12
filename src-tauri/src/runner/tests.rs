use super::*;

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
    let r = read_back(Duration::ZERO, || {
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
    let r = read_back(Duration::ZERO, || {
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
    let r = read_back(Duration::ZERO, || {
        reads += 1;
        Readback::Mismatch(3_000)
    });
    assert_eq!(r, Readback::Mismatch(3_000));
    assert_eq!(reads, READBACK_ATTEMPTS);
}
