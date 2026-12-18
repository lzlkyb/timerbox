//! Zepp 出站出口池：把不同账号固定路由到不同出口 IP，并在每个出口上独立冷却。
//!
//! 上游按出口 IP 累计登录次数限流，同一台机器所有租户共用一个出口时，一个账号撞 429
//! 会让全站一起进入冷却。出口池允许运维额外配置 `socks5://` / `http://` 代理出口
//! （例如另一家服务商的轻量 VPS 跑 gost），按 `(租户, 设备, 凭据主体)` 首次执行时
//! 确定归属并写库，之后固定不变；新增出口只分给新账号，已有账号不迁移（换 IP 容易
//! 触发 Zepp 风控）。代理不可用时只做有限重试，**绝不静默回退直连**——否则代理一挂
//! 流量会瞬间灌回共享 IP。
//!
//! 配置来自环境变量 `TIMERBOX_ZEPP_EGRESSES`（JSON 数组），例如：
//! `[{"id":"vps1","proxy_url":"socks5h://user:pass@1.2.3.4:1080"}]`。
//! 不配时只有 `direct`（本机直连）一个出口，与未引入出口池前行为一致。

use super::*;
use crate::models::TenantId;
use anyhow::{Context, Result, bail};
use reqwest::Client;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use url::Url;

/// 内置直连出口的 id，保留名不允许在配置里重复使用。
pub const DIRECT: &str = "direct";

/// 一个可用的出口：固定 id + 预建好的 reqwest 客户端 + 脱敏后的展示信息。
#[derive(Clone)]
pub struct Egress {
    id: String,
    kind: &'static str,
    summary: String,
    client: Client,
}

impl fmt::Debug for Egress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Egress")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("summary", &self.summary)
            .finish()
    }
}

impl Egress {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// 管理端展示用的出口类型：direct / socks5 / http。
    pub fn kind(&self) -> &'static str {
        self.kind
    }

    /// 脱敏后的目标描述：代理只含 `scheme://host:port`，不含账号密码。
    pub fn summary(&self) -> &str {
        &self.summary
    }
}

/// 出口池配置。至少包含一个 `direct` 出口（下标 0）。
#[derive(Clone)]
pub struct ZeppEgressConfig {
    entries: Arc<Vec<Egress>>,
}

impl fmt::Debug for ZeppEgressConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<&str> = self.entries.iter().map(|e| e.id.as_str()).collect();
        f.debug_struct("ZeppEgressConfig")
            .field("egresses", &ids)
            .finish()
    }
}

impl Default for ZeppEgressConfig {
    fn default() -> Self {
        Self {
            entries: Arc::new(vec![direct_egress()]),
        }
    }
}

fn direct_egress() -> Egress {
    Egress {
        id: DIRECT.to_string(),
        kind: "direct",
        summary: "本机直连".to_string(),
        client: reqwest::Client::builder()
            // 登录接口靠 303 的 Location 头传 code，必须禁止自动跟随
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .expect("创建 HTTP 客户端"),
    }
}

fn proxy_egress(id: &str, proxy: &Url) -> Result<Egress> {
    let kind = match proxy.scheme() {
        "socks5" | "socks5h" => "socks5",
        "http" | "https" => "http",
        other => {
            bail!("Zepp 出口 {id} 的代理协议不支持：{other}（只支持 socks5/socks5h/http/https）")
        }
    };
    if proxy.host_str().is_none() {
        bail!("Zepp 出口 {id} 的代理地址缺少主机名");
    }
    let host = proxy.host_str().unwrap_or_default();
    let port = proxy.port().unwrap_or(match kind {
        "socks5" => 1080,
        _ => 80,
    });
    // 展示串不带 userinfo，避免把代理账号密码写进管理页 / 日志
    let summary = format!("{}://{host}:{port}", proxy.scheme());
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .proxy(
            reqwest::Proxy::all(proxy.as_str())
                .with_context(|| format!("Zepp 出口 {id} 的代理地址无效"))?,
        )
        .build()
        .with_context(|| format!("创建 Zepp 出口 {id} 的 HTTP 客户端失败"))?;
    Ok(Egress {
        id: id.to_string(),
        kind,
        summary,
        client,
    })
}

#[derive(serde::Deserialize)]
struct RawEgress {
    id: String,
    #[serde(default)]
    proxy_url: Option<String>,
}

impl ZeppEgressConfig {
    /// 从环境变量读取；没配或空串时只有直连出口。
    pub fn from_env() -> Result<Self> {
        let raw = std::env::var("TIMERBOX_ZEPP_EGRESSES")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Self::parse(raw.as_deref())
    }

    /// 解析 JSON 数组配置。`None` / `[]` 表示只有直连。
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::default());
        };
        let items: Vec<RawEgress> =
            serde_json::from_str(raw).context("TIMERBOX_ZEPP_EGRESSES 必须是 JSON 数组")?;
        if items.is_empty() {
            return Ok(Self::default());
        }
        let mut entries = vec![direct_egress()];
        let mut seen = std::collections::HashSet::new();
        for item in items {
            let id = item.id.trim();
            if id.is_empty() {
                bail!("TIMERBOX_ZEPP_EGRESSES 里有出口缺少 id");
            }
            if id == DIRECT {
                bail!("出口 id 不能叫 {DIRECT}（已保留给本机直连）");
            }
            if !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                bail!("出口 id 只能包含字母、数字、下划线、横线和点：{id}");
            }
            if !seen.insert(id.to_string()) {
                bail!("出口 id 重复：{id}");
            }
            let proxy = match item
                .proxy_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(url) => Url::parse(url)
                    .with_context(|| format!("Zepp 出口 {id} 的 proxy_url 不是合法 URL"))?,
                None => bail!("Zepp 出口 {id} 缺少 proxy_url"),
            };
            entries.push(proxy_egress(id, &proxy)?);
        }
        Ok(Self {
            entries: Arc::new(entries),
        })
    }

    pub fn entries(&self) -> &[Egress] {
        &self.entries
    }

    pub fn find(&self, id: &str) -> Option<&Egress> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// 为一次 Zepp 执行确定出口。
    ///
    /// - 只有直连出口时不碰绑定表（与引入出口池前完全一致）；
    /// - 多个出口时按 `(租户, 设备, 凭据主体)` 查绑定表，没有就按稳定散列分配并写库，
    ///   之后固定不变；绑定的出口已从配置删掉时重新分配并更新。
    /// - 拿不到设备 id 时按直连处理（正常作业都有设备）。
    pub async fn resolve(
        &self,
        pool: &SqlitePool,
        tenant: TenantId,
        device_id: Option<i64>,
        subject: &str,
    ) -> Result<Egress> {
        if self.entries.len() == 1 {
            return Ok(self.entries[0].clone());
        }
        let Some(device_id) = device_id else {
            return Ok(self.entries[0].clone());
        };
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT egress_id FROM zepp_egress_bindings \
             WHERE tenant_id = ? AND device_id = ? AND subject = ?",
        )
        .bind(tenant.0)
        .bind(device_id)
        .bind(subject)
        .fetch_optional(pool)
        .await?;
        if let Some(id) = existing {
            if let Some(found) = self.find(&id) {
                return Ok(found.clone());
            }
            // 配置里删掉了这个出口：重新分配并改绑，别让账号永远失败
            let next = self.assign(tenant, device_id, subject);
            sqlx::query(
                "UPDATE zepp_egress_bindings SET egress_id = ?, updated_at = ? \
                 WHERE tenant_id = ? AND device_id = ? AND subject = ?",
            )
            .bind(&next.id)
            .bind(chrono::Utc::now().timestamp())
            .bind(tenant.0)
            .bind(device_id)
            .bind(subject)
            .execute(pool)
            .await?;
            tracing::warn!(
                "账号 {tenant_id}:{device_id}:{subject} 绑定的 Zepp 出口 {id} 已从配置移除，改绑到 {}",
                next.id,
                tenant_id = tenant.0
            );
            return Ok(next.clone());
        }
        let chosen = self.assign(tenant, device_id, subject);
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO zepp_egress_bindings \
             (tenant_id, device_id, subject, egress_id, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(tenant_id, device_id, subject) DO NOTHING",
        )
        .bind(tenant.0)
        .bind(device_id)
        .bind(subject)
        .bind(&chosen.id)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?;
        // 并发下可能别人先写入：以库里的为准，保证同账号不会出现两个出口
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT egress_id FROM zepp_egress_bindings \
             WHERE tenant_id = ? AND device_id = ? AND subject = ?",
        )
        .bind(tenant.0)
        .bind(device_id)
        .bind(subject)
        .fetch_optional(pool)
        .await?;
        if let Some(id) = stored
            && let Some(found) = self.find(&id)
        {
            return Ok(found.clone());
        }
        Ok(chosen.clone())
    }

    /// 稳定分配：同一账号总是散列到同一个出口，按当前出口数量取模。
    fn assign(&self, tenant: TenantId, device_id: i64, subject: &str) -> &Egress {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(format!("{}:{}:{}", tenant.0, device_id, subject).as_bytes());
        let digest = h.finalize();
        let n = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) as usize;
        &self.entries[n % self.entries.len()]
    }

    /// 各出口已绑定的账号数：管理端展示用。
    pub async fn binding_counts(pool: &SqlitePool) -> Result<HashMap<String, i64>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT egress_id, COUNT(*) FROM zepp_egress_bindings GROUP BY egress_id",
        )
        .fetch_all(pool)
        .await?;
        Ok(rows.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_direct_only() {
        let cfg = ZeppEgressConfig::default();
        assert_eq!(cfg.entries().len(), 1);
        assert_eq!(cfg.entries()[0].id(), DIRECT);
        assert_eq!(cfg.entries()[0].kind(), "direct");
    }

    #[test]
    fn parsing_adds_the_configured_proxies_and_masks_credentials() {
        let cfg = ZeppEgressConfig::parse(Some(
            r#"[{"id":"vps1","proxy_url":"socks5h://user:secret@1.2.3.4:1080"},
                {"id":"vps2","proxy_url":"http://user:secret@proxy.example:8080"}]"#,
        ))
        .unwrap();
        assert_eq!(cfg.entries().len(), 3);
        let v1 = cfg.find("vps1").expect("应能找到 vps1");
        assert_eq!(v1.kind(), "socks5");
        assert_eq!(
            v1.summary(),
            "socks5h://1.2.3.4:1080",
            "展示串不能带账号密码"
        );
        assert!(
            !format!("{cfg:?}").contains("secret"),
            "Debug 不能泄露代理密码"
        );
        assert_eq!(cfg.find("vps2").unwrap().kind(), "http");
        assert_eq!(
            cfg.find("vps2").unwrap().summary(),
            "http://proxy.example:8080"
        );
    }

    #[test]
    fn bad_config_is_rejected() {
        assert!(ZeppEgressConfig::parse(Some("not json")).is_err());
        assert!(
            ZeppEgressConfig::parse(Some(r#"[{"id":"direct","proxy_url":"socks5://h:1080"}]"#))
                .is_err()
        );
        assert!(
            ZeppEgressConfig::parse(Some(r#"[{"id":"a b","proxy_url":"socks5://h:1080"}]"#))
                .is_err()
        );
        assert!(
            ZeppEgressConfig::parse(Some(
                r#"[{"id":"a","proxy_url":"socks5://h:1"},{"id":"a","proxy_url":"socks5://h:2"}]"#
            ))
            .is_err()
        );
        assert!(ZeppEgressConfig::parse(Some(r#"[{"id":"a","proxy_url":"ftp://h:1"}]"#)).is_err());
        assert!(ZeppEgressConfig::parse(Some(r#"[{"id":"a"}]"#)).is_err());
        // 空数组等价于默认的直连
        let empty = ZeppEgressConfig::parse(Some("[]")).unwrap();
        assert_eq!(empty.entries().len(), 1);
    }

    #[test]
    fn assignment_is_stable_for_the_same_account() {
        let cfg = ZeppEgressConfig::parse(Some(
            r#"[{"id":"p1","proxy_url":"socks5://127.0.0.1:1080"},
                {"id":"p2","proxy_url":"socks5://127.0.0.1:1081"}]"#,
        ))
        .unwrap();
        let tenant = TenantId(1);
        let a = cfg.assign(tenant, 7, "acc-a").id().to_string();
        let again = cfg.assign(tenant, 7, "acc-a").id().to_string();
        assert_eq!(a, again, "同账号必须固定落到同一个出口");
        // 不同账号应能散到不同出口（三个出口里挑足够多的账号验证都在合法集合内）
        let ids: std::collections::HashSet<String> = (0..40)
            .map(|i| cfg.assign(tenant, 7, &format!("acc-{i}")).id().to_string())
            .collect();
        assert!(ids.len() >= 2, "40 个账号应该会分到不止一个出口：{ids:?}");
        assert!(
            ids.iter()
                .all(|id| matches!(id.as_str(), "direct" | "p1" | "p2"))
        );
    }
}
