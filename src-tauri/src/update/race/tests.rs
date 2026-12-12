use super::*;

/// 只有连接/超时/传输中断值得重试；验签失败、包太大重试多少次都一样。
#[test]
fn only_transient_errors_are_retried() {
    assert!(!retryable(&PackageDownloadError::InvalidRange));
    assert!(!retryable(&PackageDownloadError::TooLarge));
    assert!(!retryable(&PackageDownloadError::Verify("bad".into())));
    assert!(!retryable(&PackageDownloadError::Network {
        message: "disk full".into(),
        retryable: false
    }));
    assert!(retryable(&PackageDownloadError::Network {
        message: "connection reset".into(),
        retryable: true
    }));
}
