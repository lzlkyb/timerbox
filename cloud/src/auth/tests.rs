use super::*;

#[test]
fn emails_and_passwords_are_checked() {
    assert!(valid_email("a@b.co"));
    assert!(!valid_email("a@b"));
    assert!(!valid_email("a b@c.d"));
    assert!(valid_password("1234567890").is_ok());
    assert!(valid_password("123456789").is_err());
}

#[test]
fn invite_codes_are_readable_and_normalized() {
    let code = new_invite_code();
    assert_eq!(code.len(), CODE_LEN);
    assert!(!code.contains(['I', 'O', '0', '1']));
    assert_eq!(normalize_code(&format!(" {} ", code.to_lowercase())), code);
}

#[test]
fn session_tokens_are_hashed_at_rest() {
    let token = random_token(32);
    assert_eq!(token.len(), 64);
    let hash = token_hash(&token);
    assert_ne!(hash, token);
    assert_eq!(hash.len(), 64);
}

#[test]
fn login_failures_open_and_close_the_window() {
    let f = LoginFailures::default();
    assert!(f.allowed("a@b.co"));
    for _ in 0..FAIL_LIMIT {
        assert!(f.allowed("a@b.co"));
        f.note_failure("a@b.co");
    }
    assert!(!f.allowed("a@b.co"), "达到阈值后要拦住");
    f.clear("a@b.co");
    assert!(f.allowed("a@b.co"));
}

#[test]
fn login_failure_keys_have_a_fixed_memory_bound() {
    let failures = LoginFailures::default();
    for i in 0..=MAX_TRACKED_FAILURES {
        failures.note_failure(&format!("attacker-{i}@example.invalid"));
    }
    assert!(failures.inner.lock().unwrap().len() <= MAX_TRACKED_FAILURES);
}

/// 哈希/校验必须真的离开 async worker：单线程 runtime 上，哈希期间别的任务
/// 仍要被调度（改回同步调用时 worker 计数会一直是 0）。
#[tokio::test(flavor = "current_thread")]
async fn hashing_leaves_the_runtime_worker_free() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let ticks = Arc::new(AtomicUsize::new(0));
    let t = ticks.clone();
    let worker = tokio::spawn(async move {
        loop {
            tokio::task::yield_now().await;
            t.fetch_add(1, Ordering::Relaxed);
        }
    });
    let hash = hash_password("password-123").await.unwrap();
    worker.abort();
    assert!(
        ticks.load(Ordering::Relaxed) > 10,
        "哈希期间 runtime worker 被占住了"
    );
    assert!(verify_password(&hash, "password-123").await);
    assert!(!verify_password(&hash, "wrong-password").await);
}

/// 不存在的邮箱走一次占位校验再返回 false，行为不变、也不会 panic。
#[tokio::test]
async fn missing_user_hash_still_rejects() {
    assert!(!verify_login(None, "password-123").await);
    let hash = hash_password("password-123").await.unwrap();
    assert!(verify_login(Some(&hash), "password-123").await);
    assert!(!verify_login(Some(&hash), "password-124").await);
}
