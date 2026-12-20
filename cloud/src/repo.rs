//! 租户作用域的数据访问。
//!
//! 处理器拿不到裸连接池，只能拿到 `TenantRepo`；每个方法都把 `tenant_id` 写进 SQL。
//! 这不是靠自觉：隔离测试会用两个租户交叉验证每个读接口。
//!
//! 唯一的例外是 [`admin_list_tenants`]，它只给管理端用，且只返回脱敏字段。

use anyhow::Result;
use sqlx::SqlitePool;

use crate::models::{Device, Run, Task, Tenant, TenantId, TenantSummary};

pub struct TenantRepo<'a> {
    pool: &'a SqlitePool,
    tenant: TenantId,
}

impl<'a> TenantRepo<'a> {
    pub fn new(pool: &'a SqlitePool, tenant: TenantId) -> Self {
        Self { pool, tenant }
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant
    }

    pub async fn tenant(&self) -> Result<Option<Tenant>> {
        let row = sqlx::query_as::<_, Tenant>(
            "SELECT id, email, is_admin, status, created_at FROM tenants WHERE id = ?",
        )
        .bind(self.tenant.0)
        .fetch_optional(self.pool)
        .await?;
        Ok(row)
    }

    pub async fn tasks(&self) -> Result<Vec<Task>> {
        let rows = sqlx::query_as::<_, Task>(
            "SELECT t.local_id, t.kind, t.name, t.executor, t.enabled, t.schedule_json, \
                    t.template_id, t.connection_local_id, t.cloud_capable, t.updated_at, \
                    t.paused, \
                    t.next_run_at, t.timezone, t.device_id, d.name AS device_name \
             FROM tasks t LEFT JOIN devices d ON d.id = t.device_id AND d.tenant_id = t.tenant_id \
             WHERE t.tenant_id = ? ORDER BY d.name, t.name, t.local_id",
        )
        .bind(self.tenant.0)
        .fetch_all(self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn runs(&self, limit: i64) -> Result<Vec<Run>> {
        let limit = limit.clamp(1, 200);
        let rows = sqlx::query_as::<_, Run>(
            "SELECT id, device_id, task_local_id, site, account, business_day, outcome, detail, trigger, \
                    elapsed_ms, retry_after, created_at, balance_json \
             FROM runs WHERE tenant_id = ? ORDER BY created_at DESC LIMIT ?",
        )
        .bind(self.tenant.0)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn devices(&self) -> Result<Vec<Device>> {
        let rows = sqlx::query_as::<_, Device>(
            "SELECT id, name, last_seen_at, created_at FROM devices \
             WHERE tenant_id = ? ORDER BY created_at",
        )
        .bind(self.tenant.0)
        .fetch_all(self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn counts(&self) -> Result<Counts> {
        let tasks: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ?")
            .bind(self.tenant.0)
            .fetch_one(self.pool)
            .await?;
        let today_start = chrono::Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|d| d.and_local_timezone(chrono::Local).single())
            .map(|d| d.timestamp())
            .unwrap_or(0);
        let runs_today: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM runs WHERE tenant_id = ? AND created_at >= ?")
                .bind(self.tenant.0)
                .bind(today_start)
                .fetch_one(self.pool)
                .await?;
        let runs_total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM runs WHERE tenant_id = ?")
            .bind(self.tenant.0)
            .fetch_one(self.pool)
            .await?;
        Ok(Counts {
            tasks: tasks.0,
            runs_today: runs_today.0,
            runs_total: runs_total.0,
        })
    }

    /// 业务日去重：这一格是不是已经处理过了。执行器在提交前必须先问这一句。
    pub async fn has_claim(
        &self,
        site: &str,
        account: &str,
        item: &str,
        day: &str,
    ) -> Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM claims WHERE tenant_id = ? AND site = ? AND account = ? \
             AND item = ? AND day = ?",
        )
        .bind(self.tenant.0)
        .bind(site)
        .bind(account)
        .bind(item)
        .bind(day)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.is_some())
    }

    /// 读凭据密文给执行器用。调用方拿到的是密文，解密必须走 `Keyring::open`，
    /// 而且 aad 里要带用途与主体，等价于把「这把密文只能干这件事」写死。
    pub async fn credential_ciphertext(
        &self,
        kind: &str,
        subject: &str,
    ) -> Result<Option<CredentialBlob>> {
        let row: Option<(Vec<u8>, i64, String)> = sqlx::query_as(
            "SELECT ciphertext, key_version, fingerprint FROM credentials \
             WHERE tenant_id = ? AND kind = ? AND subject = ?",
        )
        .bind(self.tenant.0)
        .bind(kind)
        .bind(subject)
        .fetch_optional(self.pool)
        .await?;
        Ok(
            row.map(|(ciphertext, key_version, fingerprint)| CredentialBlob {
                ciphertext,
                key_version,
                fingerprint,
            }),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub tasks: i64,
    pub runs_today: i64,
    pub runs_total: i64,
}

#[derive(Debug, Clone)]
pub struct CredentialBlob {
    pub ciphertext: Vec<u8>,
    pub key_version: i64,
    pub fingerprint: String,
}

/// 注册来源的 SQL 表达式（租户表别名 `t`）。与 `labels::register_source_label` 对应：
/// 有已用邀请码算 invite，管理员算 admin，免费套餐或有开放注册审计算 open，其余归 admin。
pub const REGISTER_SOURCE_SQL: &str = "CASE \
    WHEN EXISTS (SELECT 1 FROM invites i WHERE i.used_by = t.id) THEN 'invite' \
    WHEN t.is_admin = 1 THEN 'admin' \
    WHEN t.plan = 'free' OR EXISTS (SELECT 1 FROM audit a WHERE a.tenant_id = t.id AND a.action = 'tenant.register') THEN 'open' \
    ELSE 'admin' END";

/// 管理端：列租户。故意不带密码哈希与任何凭据；只给管理端 handler 调用。
pub async fn admin_list_tenants(pool: &SqlitePool) -> Result<Vec<TenantSummary>> {
    let sql = format!(
        "SELECT t.id, t.email, t.is_admin, t.status, t.created_at, {} AS source, t.plan \
         FROM tenants t ORDER BY t.id",
        REGISTER_SOURCE_SQL
    );
    let rows = sqlx::query_as::<_, TenantSummary>(&sql)
        .fetch_all(pool)
        .await?;
    Ok(rows)
}
