use super::*;

#[derive(Serialize)]
pub(super) struct Me {
    pub(super) tenant_id: i64,
    pub(super) email: String,
    pub(super) is_admin: bool,
}

#[derive(Deserialize)]
pub(super) struct LimitQuery {
    pub(super) limit: Option<i64>,
}

#[derive(Serialize)]
pub(super) struct TaskJson {
    pub(super) local_id: String,
    pub(super) kind: String,
    pub(super) name: String,
    pub(super) executor: String,
    pub(super) enabled: bool,
    pub(super) paused: bool,
    pub(super) updated_at: i64,
}

#[derive(Serialize)]
pub(super) struct RunJson {
    pub(super) id: String,
    pub(super) task_local_id: String,
    pub(super) site: Option<String>,
    pub(super) account: Option<String>,
    pub(super) business_day: String,
    pub(super) outcome: String,
    pub(super) detail: String,
    pub(super) trigger: String,
    pub(super) created_at: i64,
    pub(super) balance: Option<String>,
}

pub(super) struct DeviceRow {
    pub(super) id: i64,
    pub(super) name: String,
    pub(super) last_seen: String,
    pub(super) created: String,
    pub(super) online: bool,
}

pub(super) struct CommandRowView {
    pub(super) task: String,
    pub(super) status: String,
    pub(super) created: String,
    pub(super) detail: String,
}

#[derive(Template)]
#[template(path = "devices.html")]
pub(super) struct DevicesView {
    pub(super) csrf: String,
    pub(super) email: String,
    pub(super) is_admin: bool,
    pub(super) devices: Vec<DeviceRow>,
    pub(super) commands: Vec<CommandRowView>,
    pub(super) new_code: String,
    pub(super) error: String,
}

#[derive(Deserialize)]
pub(super) struct TriggerForm {
    pub(super) device: i64,
    pub(super) task: String,
    #[serde(rename = "_csrf")]
    pub(super) csrf: String,
}

#[derive(Deserialize)]
pub(super) struct PairReq {
    pub(super) code: String,
    #[serde(default)]
    pub(super) name: String,
}

#[derive(Deserialize)]
pub(super) struct SnapshotReq {
    #[serde(default)]
    pub(super) schema: u32,
    pub(super) tasks: Vec<SnapshotTask>,
    #[serde(default)]
    pub(super) handoffs: crate::device::Handoffs,
}

#[derive(Deserialize)]
pub(super) struct AckReq {
    pub(super) status: String,
    #[serde(default)]
    pub(super) detail: String,
}

#[derive(Deserialize)]
pub(super) struct SinceQuery {
    pub(super) since: Option<i64>,
    pub(super) limit: Option<i64>,
}
