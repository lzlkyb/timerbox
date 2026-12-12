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
