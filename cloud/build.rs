use chrono::{SecondsFormat, Utc};

fn main() {
    // 新增迁移文件也要重建 sqlx 的嵌入清单。
    for path in [
        "src",
        "templates",
        "migrations",
        "CHANGELOG.md",
        "build.rs",
        "Cargo.toml",
        "Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    for key in ["TIMERBOX_REVISION", "TIMERBOX_BUILT_AT"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    // 本地源码可能有未提交修改，只为显式注入的发布构建标记提交号。
    let revision = std::env::var("TIMERBOX_REVISION").unwrap_or_default();
    let revision = if revision.is_empty() {
        "dev"
    } else {
        &revision
    };
    assert!(
        revision == "dev"
            || (revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()))
    );
    let built_at = std::env::var("TIMERBOX_BUILT_AT").unwrap_or_default();
    let time = if built_at.is_empty() {
        Utc::now()
    } else {
        chrono::DateTime::parse_from_rfc3339(&built_at)
            .expect("TIMERBOX_BUILT_AT must be RFC3339")
            .to_utc()
    };
    println!("cargo:rustc-env=TIMERBOX_REVISION={revision}");
    println!(
        "cargo:rustc-env=TIMERBOX_BUILT_AT={}",
        time.to_rfc3339_opts(SecondsFormat::Secs, true)
    );
}
