//! 管理员接口的类型与调用。权限判定完全在云端：桌面端只负责带着当前会话令牌
//! 发请求，服务端每次都会重新核对 `is_admin`。

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::CloudClient;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AdminStats {
    pub installs: Option<serde_json::Value>,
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
    /// 服务端附带的中文名称
    #[serde(default)]
    pub label: Option<String>,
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
    /// 注册来源：open / invite / admin
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub status_label: Option<String>,
    #[serde(default)]
    pub source_label: Option<String>,
    pub created_at: i64,
    // 旧服务没有会员字段，不能将缺失值解释为免费档或未暂停。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(default)]
    pub current_period_end: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspended: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminSite {
    pub site: String,
    pub daily_cap: i64,
    pub status: String,
    #[serde(default)]
    pub status_label: Option<String>,
    pub used_today: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminAudit {
    pub tenant_id: Option<i64>,
    pub at: i64,
    pub actor: String,
    pub action: String,
    #[serde(default)]
    pub action_label: Option<String>,
    pub detail: String,
    #[serde(default)]
    pub detail_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminOverview {
    pub registration: String,
    #[serde(default)]
    pub registration_label: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub membership_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_timezone: Option<String>,
    // 与独立会员报表接口一致，聚合项在前端按服务端版本读取。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_gift: Option<serde_json::Value>,
    #[serde(default)]
    pub zepp_egresses: Vec<AdminZeppEgress>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminZeppEgress {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub bound_accounts: i64,
    pub cooldown_seconds: i64,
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

    /// 管理员给普通用户改密或重置。`mode = "reset"` 时服务端随机生成临时密码，
    /// 只在本次响应返回一次；`mode = "set"` 时使用调用方给的 `password`。
    pub fn admin_set_user_password(
        &self,
        tenant_id: i64,
        mode: &str,
        password: &str,
    ) -> Result<Option<String>, String> {
        let v = self.post(
            &format!("/api/app/admin/tenants/{tenant_id}/password"),
            &json!({"mode": mode, "password": password}),
        )?;
        Ok(v["temporary_password"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned))
    }

    /// 管理员改自己的密码。成功后服务端会吊销该账号的全部会话；返回是否已吊销。
    pub fn admin_change_own_password(
        &self,
        old_password: &str,
        new_password: &str,
    ) -> Result<bool, String> {
        let v = self.post(
            "/api/app/admin/account/password",
            &json!({"old_password": old_password, "new_password": new_password}),
        )?;
        Ok(v["session_expired"].as_bool().unwrap_or(false))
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
