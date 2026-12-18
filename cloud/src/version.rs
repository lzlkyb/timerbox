//! 运行中的服务和离线镜像共用同一份构建信息。
use serde_json::{Value, json};

pub const API_VERSION: u32 = 1;
pub const SNAPSHOT_SCHEMA: u32 = 4;
pub const REVISION: &str = env!("TIMERBOX_REVISION");
pub const BUILT_AT: &str = env!("TIMERBOX_BUILT_AT");

pub fn metadata() -> Value {
    json!({
        "service": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "revision": REVISION,
        "built_at": BUILT_AT,
        "api_version": API_VERSION,
        "snapshot_schema": SNAPSHOT_SCHEMA,
    })
}

pub fn manifest() -> Value {
    let mut info = metadata();
    info["migrations"] = Value::Array(
        crate::db::MIGRATOR
            .iter()
            .map(|m| {
                json!({
                    "version": m.version,
                    "checksum": hex::encode(&m.checksum),
                })
            })
            .collect(),
    );
    info
}
