//! 管理员接口的类型与调用。权限判定完全在云端：桌面端只负责带着当前会话令牌
//! 发请求，服务端每次都会重新核对 `is_admin`。

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::CloudClient;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AdminStats {
    pub tenants: i64,
    pub active_tenants: i64,
    pub new_tenants_7d: i64,
    pub devices: i64,
    pub active_devices_24h: i64,
    pub cloud_tasks: i64,
    pub runs_today: i64,
    pub runs_7d: i64,
    pub successful_runs_7d: i64,
    pub failed_runs_7d: i64,
    pub attention_runs_7d: i64,
    pub due_jobs: i64,
    pub oldest_due_seconds: i64,
    pub failed_notifications: i64,
}

impl Default for AdminStats {
    fn default() -> Self {
        Self {
            tenants: 0,
            active_tenants: 0,
            new_tenants_7d: 0,
            devices: 0,
            active_devices_24h: 0,
            cloud_tasks: 0,
            runs_today: 0,
            runs_7d: 0,
            successful_runs_7d: 0,
            failed_runs_7d: 0,
            attention_runs_7d: 0,
            due_jobs: 0,
            oldest_due_seconds: 0,
            failed_notifications: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminDay {
    pub day: String,
    pub tenants: i64,
    pub runs: i64,
    pub successful_runs: i64,
    pub failed_runs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminWorker {
    pub name: String,
    pub up: bool,
    pub restarts: u64,
    pub errors: u64,
    pub last_poll_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminTenant {
    pub id: i64,
    pub email: String,
    pub is_admin: bool,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminSite {
    pub site: String,
    pub daily_cap: i64,
    pub status: String,
    pub used_today: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminAudit {
    pub tenant_id: Option<i64>,
    pub at: i64,
    pub actor: String,
    pub action: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminOverview {
    pub registration: String,
    pub smtp_configured: bool,
    pub key_version: i64,
    pub tenants: Vec<AdminTenant>,
    pub sites: Vec<AdminSite>,
    pub audit: Vec<AdminAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<AdminStats>,
    #[serde(default)]
    pub trends: Vec<AdminDay>,
    #[serde(default)]
    pub workers: Vec<AdminWorker>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminInvite {
    pub code: String,
    pub url: String,
    pub expires_in_days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminRotate {
    pub rotated: u64,
    pub key_version: i64,
}

impl CloudClient {
    pub fn admin_overview(&self) -> Result<AdminOverview, String> {
        let v = self.get("/api/app/admin/overview")?;
        serde_json::from_value(v).map_err(|e| format!("管理概览响应不正确: {e}"))
    }

    pub fn admin_create_invite(&self) -> Result<AdminInvite, String> {
        let v = self.post("/api/app/admin/invites", &json!({}))?;
        serde_json::from_value(v).map_err(|e| format!("邀请码响应不正确: {e}"))
    }

    pub fn admin_set_tenant_status(&self, tenant_id: i64, status: &str) -> Result<(), String> {
        self.post(
            &format!("/api/app/admin/tenants/{tenant_id}/status"),
            &json!({"status": status}),
        )?;
        Ok(())
    }

    pub fn admin_set_registration(&self, mode: &str) -> Result<(), String> {
        self.post("/api/app/admin/registration", &json!({"mode": mode}))?;
        Ok(())
    }

    pub fn admin_set_site(
        &self,
        site: &str,
        daily_cap: Option<i64>,
        status: &str,
    ) -> Result<(), String> {
        let mut body = json!({"site": site, "status": status});
        if let Some(cap) = daily_cap {
            body["daily_cap"] = json!(cap);
        }
        self.post("/api/app/admin/sites", &body)?;
        Ok(())
    }

    pub fn admin_rotate_keys(&self) -> Result<AdminRotate, String> {
        let v = self.post("/api/app/admin/rotate-keys", &json!({}))?;
        serde_json::from_value(v).map_err(|e| format!("密钥轮换响应不正确: {e}"))
    }
}
