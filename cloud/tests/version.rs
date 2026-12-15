use std::process::Command;

#[tokio::test]
async fn offline_manifest_matches_applied_migrations() {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_timerbox-cloud"))
        .arg("--version-json")
        .current_dir(dir.path())
        .env("TIMERBOX_MASTER_KEY", "unused.key")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(dir.path().read_dir().unwrap().next().is_none());
    let info: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    chrono::DateTime::parse_from_rfc3339(info["built_at"].as_str().unwrap()).unwrap();
    let pool = timerbox_cloud::db::connect(&dir.path().join("test.db"))
        .await
        .unwrap();
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT version, lower(hex(checksum)) FROM _sqlx_migrations WHERE success ORDER BY version",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let migrations = info["migrations"].as_array().unwrap();
    assert_eq!(migrations.len(), rows.len());
    for (migration, (version, checksum)) in migrations.iter().zip(rows) {
        assert_eq!(migration["version"], version);
        assert_eq!(migration["checksum"], checksum);
    }
}
