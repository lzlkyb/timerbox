//! Administrator-only, bounded reporting queries. Select only display metadata:
//! generic row rendering must never turn into SELECT * on a table with secrets.
//!
//! SQL 只取原始编码和 Unix 秒；时间换算成北京时间、枚举翻译成中文都在 Rust 侧
//! 按 [`Col`] 统一处理，筛选日期也按北京日切。
use serde::{Deserialize, Serialize};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub section: String,
    pub q: String,
    pub status: String,
    pub tenant: Option<i64>,
    pub device: Option<i64>,
    pub site: String,
    pub task_id: String,
    pub days: i64,
    pub day: String,
    pub page: i64,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            section: "users".into(),
            q: String::new(),
            status: String::new(),
            tenant: None,
            device: None,
            site: String::new(),
            task_id: String::new(),
            days: 7,
            day: String::new(),
            page: 1,
        }
    }
}

impl Filter {
    pub fn normalize(mut self) -> Result<Self, &'static str> {
        if !matches!(
            self.section.as_str(),
            "users" | "devices" | "tasks" | "runs" | "jobs" | "notifications" | "audit"
        ) {
            return Err("未知的管理报表");
        }
        self.page = self.page.clamp(1, 100_000);
        self.days = self
            .days
            .clamp(1, if self.section == "audit" { 180 } else { 90 });
        if self.section == "notifications" {
            self.days = self.days.min(30);
        }
        self.q = self.q.trim().chars().take(120).collect();
        self.status = self.status.trim().chars().take(80).collect();
        self.site = self.site.trim().chars().take(253).collect();
        self.task_id = self.task_id.trim().chars().take(128).collect();
        if !self.day.is_empty() && chrono::NaiveDate::parse_from_str(&self.day, "%Y-%m-%d").is_err()
        {
            return Err("日期格式应为 YYYY-MM-DD");
        }
        Ok(self)
    }

    pub fn url(&self, page: i64) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("section", &self.section)
            .append_pair("q", &self.q)
            .append_pair("status", &self.status)
            .append_pair("site", &self.site)
            .append_pair("task_id", &self.task_id)
            .append_pair("days", &self.days.to_string())
            .append_pair("day", &self.day)
            .append_pair("page", &page.to_string());
        if let Some(id) = self.tenant {
            query.append_pair("tenant", &id.to_string());
        }
        if let Some(id) = self.device {
            query.append_pair("device", &id.to_string());
        }
        format!("/admin/report?{}", query.finish())
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub title: &'static str,
    pub description: &'static str,
    pub headers: Vec<&'static str>,
    pub rows: Vec<ReportRow>,
    pub total: i64,
    pub page: i64,
    pub pages: i64,
}

#[derive(Debug, Serialize)]
pub struct ReportRow {
    pub tenant: i64,
    pub device_id: Option<i64>,
    pub link_key_query: String,
    pub cells: Vec<String>,
}

/// 每一列的展示转换方式。
#[derive(Clone, Copy)]
enum Col {
    Text,
    /// Unix 秒 → 北京时间
    Time,
    /// Unix 秒，0 视为「从未在线」
    TimeOrNeverOnline,
    /// Unix 秒，0 视为「暂无记录」
    TimeOrNeverRun,
    /// Unix 秒，0 视为「尚未开始」
    TimeOrNotStarted,
    /// Unix 秒，0 视为「未送达」
    TimeOrUndelivered,
    /// 毫秒数
    DurationMs,
    Outcome,
    Trigger,
    JobStatus,
    NotifLevel,
    NotifStatus,
    NotifyError,
    AuditAction,
    AuditDetail,
    Kind,
    Executor,
    UserStatus,
    RegisterSource,
}

fn format_cell(kind: Col, raw: &str) -> String {
    use crate::labels;
    match kind {
        Col::Text => raw.to_string(),
        Col::Time => raw
            .parse::<i64>()
            .map(crate::bjtime::fmt)
            .unwrap_or_else(|_| raw.to_string()),
        Col::TimeOrNeverOnline => match raw.parse::<i64>() {
            Ok(0) | Err(_) => "从未在线".into(),
            Ok(ts) => crate::bjtime::fmt(ts),
        },
        Col::TimeOrNeverRun => match raw.parse::<i64>() {
            Ok(0) | Err(_) => "暂无记录".into(),
            Ok(ts) => crate::bjtime::fmt(ts),
        },
        Col::TimeOrNotStarted => match raw.parse::<i64>() {
            Ok(0) | Err(_) => "尚未开始".into(),
            Ok(ts) => crate::bjtime::fmt(ts),
        },
        Col::TimeOrUndelivered => match raw.parse::<i64>() {
            Ok(0) | Err(_) => "未送达".into(),
            Ok(ts) => crate::bjtime::fmt(ts),
        },
        Col::DurationMs => match raw.parse::<i64>() {
            Ok(ms) if ms >= 1000 => format!("{:.1} 秒", ms as f64 / 1000.0),
            Ok(ms) => format!("{ms} 毫秒"),
            Err(_) => raw.to_string(),
        },
        Col::Outcome => labels::outcome_label(raw),
        Col::Trigger => labels::trigger_label(raw),
        Col::JobStatus => labels::job_status_label(raw),
        Col::NotifLevel => labels::level_label(raw),
        Col::NotifStatus => labels::notify_status_label(raw),
        Col::NotifyError => labels::notify_error_summary(raw),
        Col::AuditAction => labels::action_label(raw),
        Col::AuditDetail => labels::audit_detail(raw),
        Col::Kind => labels::kind_label(raw),
        Col::Executor => match raw {
            "cloud" => "云端".into(),
            "local" => "本机".into(),
            other => other.into(),
        },
        Col::UserStatus => labels::tenant_status_label(raw),
        Col::RegisterSource => labels::register_source_label(raw),
    }
}

struct Source {
    title: &'static str,
    description: &'static str,
    from: &'static str,
    select: &'static str,
    headers: &'static [&'static str],
    cols: &'static [Col],
    search: &'static str,
    status: &'static str,
    time: &'static str,
    order: &'static str,
    link_key: &'static str,
    device_id: &'static str,
}

fn source(section: &str) -> Source {
    use Col::*;
    match section {
        "devices" => Source {
            title: "设备",
            description: "最近在线时间来自设备心跳。超过 24 小时无心跳不代表设备永久离线。时间均为北京时间。",
            from: "devices x JOIN tenants t ON t.id=x.tenant_id",
            select: "x.id AS entity,t.id AS tenant,t.email AS c0,x.name AS c1,CAST(COALESCE(x.last_seen_at,0) AS TEXT) AS c2,CAST(x.created_at AS TEXT) AS c3,CAST((SELECT COUNT(*) FROM tasks z WHERE z.tenant_id=t.id AND z.device_id=x.id) AS TEXT) AS c4",
            headers: &["用户", "设备", "最近在线", "创建时间", "任务数"],
            cols: &[Text, Text, TimeOrNeverOnline, Time, Text],
            search: "t.email || ' ' || x.name",
            status: "",
            time: "",
            order: "COALESCE(x.last_seen_at,0) DESC,x.id DESC",
            link_key: "''",
            device_id: "x.id",
        },
        "tasks" => Source {
            title: "任务",
            description: "云端同步到的任务镜像。任务按租户、设备与本地 ID 共同区分；本地未接入云端的任务不在此列。时间均为北京时间。",
            from: "tasks x JOIN tenants t ON t.id=x.tenant_id LEFT JOIN devices d ON d.id=x.device_id AND d.tenant_id=x.tenant_id",
            select: "x.id AS entity,t.id AS tenant,t.email AS c0,COALESCE(d.name,'来源未知') || ' · ' || x.local_id AS c1,x.name AS c2,x.kind AS c3,x.executor AS c4,CASE WHEN x.enabled=1 THEN '启用' ELSE '暂停' END AS c5,CAST(COALESCE(x.next_run_at,0) AS TEXT) AS c6,x.timezone AS c7",
            headers: &[
                "用户",
                "设备 / 本地 ID",
                "任务名称",
                "类型",
                "执行位置",
                "状态",
                "下次执行",
                "计划时区",
            ],
            cols: &[Text, Text, Text, Kind, Executor, Text, TimeOrNeverRun, Text],
            search: "t.email || ' ' || x.name || ' ' || x.local_id || ' ' || COALESCE(d.name,'')",
            status: "x.executor",
            time: "",
            order: "x.updated_at DESC,x.id DESC",
            link_key: "x.local_id",
            device_id: "x.device_id",
        },
        "runs" => Source {
            title: "执行记录",
            description: "运行记录保留 90 天。一次重试会生成独立记录；成功率按记录计，已签到也计为成功。旧记录设备缺失时不猜测归属。时间均为北京时间。",
            from: "runs x JOIN tenants t ON t.id=x.tenant_id LEFT JOIN devices d ON d.id=x.device_id AND d.tenant_id=x.tenant_id",
            select: "x.id AS entity,t.id AS tenant,CAST(x.created_at AS TEXT) AS c0,t.email AS c1,COALESCE(d.name,'来源未知') || ' · ' || x.task_local_id AS c2,COALESCE(x.site,'—') AS c3,x.outcome AS c4,CAST(x.elapsed_ms AS TEXT) AS c5,x.trigger AS c6,x.detail AS c7",
            headers: &[
                "时间",
                "用户",
                "设备 / 任务",
                "站点",
                "结果",
                "耗时",
                "触发方式",
                "详情",
            ],
            cols: &[Time, Text, Text, Text, Outcome, DurationMs, Trigger, Text],
            search: "t.email || ' ' || x.task_local_id || ' ' || COALESCE(x.site,'') || ' ' || x.detail",
            status: "x.outcome",
            time: "x.created_at",
            order: "x.created_at DESC,x.rowid DESC",
            link_key: "x.task_local_id",
            device_id: "x.device_id",
        },
        "jobs" => Source {
            title: "作业队列",
            description: "按实际作业查看排队、运行、重试与结算状态。仅排队中且已到执行时间的作业计入积压，未来计划不计入。保留 90 天。时间均为北京时间。",
            from: "cloud_jobs x JOIN tenants t ON t.id=x.tenant_id LEFT JOIN devices d ON d.id=x.device_id AND d.tenant_id=x.tenant_id",
            select: "x.id AS entity,t.id AS tenant,t.email AS c0,COALESCE(d.name,'来源未知') || ' · ' || x.task_local_id AS c1,x.status AS c2,CAST(x.attempts AS TEXT) AS c3,CAST(x.run_at AS TEXT) AS c4,CAST(COALESCE(x.started_at,0) AS TEXT) AS c5,x.business_day AS c6,x.detail AS c7",
            headers: &[
                "用户",
                "设备 / 任务",
                "状态",
                "尝试次数",
                "执行 / 重试时间",
                "开始时间",
                "业务日",
                "详情",
            ],
            cols: &[
                Text,
                Text,
                JobStatus,
                Text,
                Time,
                TimeOrNotStarted,
                Text,
                Text,
            ],
            search: "t.email || ' ' || x.task_local_id || ' ' || x.detail",
            status: "x.status",
            time: "x.created_at",
            order: "x.updated_at DESC,x.id DESC",
            link_key: "x.task_local_id",
            device_id: "x.device_id",
        },
        "notifications" => Source {
            title: "通知投递",
            description: "通知保留 30 天。失败状态表示未送达，错误摘要不含通知渠道凭据。时间均为北京时间。",
            from: "notifications x JOIN tenants t ON t.id=x.tenant_id",
            select: "x.id AS entity,t.id AS tenant,CAST(x.created_at AS TEXT) AS c0,t.email AS c1,x.level AS c2,x.title AS c3,x.status AS c4,CAST(x.attempts AS TEXT) AS c5,CAST(COALESCE(x.sent_at,0) AS TEXT) AS c6,x.last_error AS c7",
            headers: &[
                "创建时间",
                "用户",
                "级别",
                "标题",
                "状态",
                "尝试次数",
                "送达时间",
                "错误摘要",
            ],
            cols: &[
                Time,
                Text,
                NotifLevel,
                Text,
                NotifStatus,
                Text,
                TimeOrUndelivered,
                NotifyError,
            ],
            search: "t.email || ' ' || x.title || ' ' || x.last_error",
            status: "x.status",
            time: "x.created_at",
            order: "x.created_at DESC,x.id DESC",
            link_key: "''",
            device_id: "NULL",
        },
        "audit" => Source {
            title: "安全审计",
            description: "审计保留 180 天。记录操作者、动作和脱敏详情，查看与执行管理操作均需管理员权限。时间均为北京时间。",
            from: "audit x LEFT JOIN tenants t ON t.id=x.tenant_id",
            select: "x.id AS entity,COALESCE(x.tenant_id,0) AS tenant,CAST(x.at AS TEXT) AS c0,COALESCE(t.email,'全站') AS c1,x.actor AS c2,x.action AS c3,x.detail AS c4",
            headers: &["时间", "用户范围", "操作者", "动作", "详情"],
            cols: &[Time, Text, Text, AuditAction, AuditDetail],
            search: "COALESCE(t.email,'') || ' ' || x.actor || ' ' || x.action || ' ' || x.detail",
            status: "x.action",
            time: "x.at",
            order: "x.at DESC,x.id DESC",
            link_key: "''",
            device_id: "NULL",
        },
        _ => Source {
            title: "用户与设备",
            description: "用户设备、任务数量和最近执行摘要。正常表示未被封禁，活跃情况需结合设备心跳和运行记录判断。时间均为北京时间。",
            from: "tenants x JOIN tenants t ON t.id=x.id",
            select: "x.id AS entity,t.id AS tenant,t.email AS c0,CASE WHEN t.is_admin=1 THEN '管理员' ELSE '用户' END AS c1,t.status AS c2,CAST(t.created_at AS TEXT) AS c3,CAST((SELECT COUNT(*) FROM devices d WHERE d.tenant_id=t.id) AS TEXT) AS c4,CAST((SELECT COUNT(*) FROM tasks z WHERE z.tenant_id=t.id) AS TEXT) AS c5,CAST(COALESCE((SELECT MAX(r.created_at) FROM runs r WHERE r.tenant_id=t.id),0) AS TEXT) AS c6,__REGISTER_SOURCE__ AS c7",
            headers: &[
                "邮箱",
                "角色",
                "状态",
                "注册时间",
                "设备数",
                "任务数",
                "最近执行",
                "注册来源",
            ],
            cols: &[
                Text,
                Text,
                UserStatus,
                Time,
                Text,
                Text,
                TimeOrNeverRun,
                RegisterSource,
            ],
            search: "t.email",
            status: "t.status",
            time: "",
            order: "t.created_at DESC,t.id DESC",
            link_key: "''",
            device_id: "NULL",
        },
    }
}

fn conditions(builder: &mut QueryBuilder<'_, Sqlite>, filter: &Filter, src: &Source) {
    builder.push(" WHERE 1=1");
    if let Some(tenant) = filter.tenant {
        builder.push(" AND t.id=").push_bind(tenant);
    }
    if let Some(device) = filter.device {
        if filter.section == "devices" {
            builder.push(" AND x.id=").push_bind(device);
        } else if matches!(filter.section.as_str(), "tasks" | "runs" | "jobs") {
            builder.push(" AND x.device_id=").push_bind(device);
        }
    }
    if !filter.task_id.is_empty() && matches!(filter.section.as_str(), "tasks" | "runs" | "jobs") {
        builder
            .push(" AND ")
            .push(if filter.section == "tasks" {
                "x.local_id"
            } else {
                "x.task_local_id"
            })
            .push("=")
            .push_bind(filter.task_id.clone());
    }
    if !filter.q.is_empty() {
        builder
            .push(" AND instr(lower(")
            .push(src.search)
            .push("),lower(")
            .push_bind(filter.q.clone())
            .push("))>0");
    }
    if !filter.status.is_empty() && !src.status.is_empty() {
        if filter.section == "jobs" && filter.status == "due" {
            builder
                .push(" AND x.status='queued' AND x.run_at<=")
                .push_bind(chrono::Utc::now().timestamp());
        } else {
            builder
                .push(" AND ")
                .push(src.status)
                .push("=")
                .push_bind(filter.status.clone());
        }
    }
    if filter.section == "runs" && !filter.site.is_empty() {
        builder.push(" AND x.site=").push_bind(filter.site.clone());
    }
    if !src.time.is_empty() {
        // 筛选日期按北京日切：北京 00:00 对应 UTC 前一日 16:00。
        let today = crate::bjtime::today();
        let start = if filter.day.is_empty() {
            today - chrono::Days::new((filter.days - 1) as u64)
        } else {
            chrono::NaiveDate::parse_from_str(&filter.day, "%Y-%m-%d").expect("normalized date")
        };
        let end = if filter.day.is_empty() {
            today + chrono::Days::new(1)
        } else {
            start + chrono::Days::new(1)
        };
        builder
            .push(" AND ")
            .push(src.time)
            .push(">=")
            .push_bind(crate::bjtime::day_start_ts(start));
        builder
            .push(" AND ")
            .push(src.time)
            .push("<")
            .push_bind(crate::bjtime::day_start_ts(end));
    }
}

pub async fn report(pool: &SqlitePool, filter: &Filter) -> anyhow::Result<Report> {
    let src = source(&filter.section);
    let mut count = QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM ");
    count.push(src.from);
    conditions(&mut count, filter, &src);
    let total: i64 = count.build_query_scalar().fetch_one(pool).await?;
    let pages = ((total + 24) / 25).max(1);
    let page = filter.page.min(pages);
    let mut query = QueryBuilder::<Sqlite>::new("SELECT ");
    query
        .push(
            src.select
                .replace("__REGISTER_SOURCE__", crate::repo::REGISTER_SOURCE_SQL),
        )
        .push(",")
        .push(src.link_key)
        .push(" AS link_key,")
        .push(src.device_id)
        .push(" AS device_id FROM ")
        .push(src.from);
    conditions(&mut query, filter, &src);
    query
        .push(" ORDER BY ")
        .push(src.order)
        .push(" LIMIT 25 OFFSET ")
        .push_bind((page - 1) * 25);
    let data = query.build().fetch_all(pool).await?;
    let rows = data
        .iter()
        .map(|row| {
            let link_key: String = row.try_get("link_key")?;
            let mut task_query = url::form_urlencoded::Serializer::new(String::new());
            task_query.append_pair("task_id", &link_key);
            Ok(ReportRow {
                tenant: row.try_get("tenant")?,
                device_id: row.try_get("device_id")?,
                link_key_query: if link_key.is_empty() {
                    String::new()
                } else {
                    task_query.finish()
                },
                cells: src
                    .cols
                    .iter()
                    .enumerate()
                    .map(|(i, kind)| {
                        let raw: String = row.try_get(format!("c{i}").as_str())?;
                        Ok(format_cell(*kind, &raw))
                    })
                    .collect::<Result<Vec<_>, sqlx::Error>>()?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    Ok(Report {
        title: src.title,
        description: src.description,
        headers: src.headers.to_vec(),
        rows,
        total,
        page,
        pages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_render_chinese_and_beijing_time() {
        // 2026-12-17 00:36 UTC = 2026-12-17 08:36 北京时间
        assert_eq!(
            format_cell(Col::Time, "1797467760"),
            "2026-12-17 08:36 北京时间"
        );
        assert_eq!(format_cell(Col::TimeOrNeverOnline, "0"), "从未在线");
        assert_eq!(format_cell(Col::Outcome, "checked-in"), "签到成功");
        assert_eq!(format_cell(Col::Trigger, "schedule"), "定时");
        assert_eq!(format_cell(Col::Executor, "cloud"), "云端");
        assert_eq!(format_cell(Col::DurationMs, "1500"), "1.5 秒");
        assert_eq!(format_cell(Col::DurationMs, "120"), "120 毫秒");
        assert_eq!(
            format_cell(Col::AuditAction, "credential.upsert"),
            "上传凭据"
        );
        assert_eq!(format_cell(Col::UserStatus, "disabled"), "已封禁");
        assert_eq!(format_cell(Col::RegisterSource, "open"), "开放注册");
        assert_eq!(format_cell(Col::RegisterSource, "invite"), "邀请注册");
        assert_eq!(format_cell(Col::RegisterSource, "admin"), "管理员创建");
    }

    /// 北京时间 2026-12-17 00:30 的记录（UTC 还是 16 日 16:30）应归入 17 日，
    /// 筛选 16 日时查不到——证明日期筛选按北京日切而不是 UTC。
    #[tokio::test]
    async fn day_filter_uses_beijing_boundary_and_cells_are_chinese() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO tenants (id,email,password_hash,plan,created_at) VALUES (1,'u@example.com','x','free',0);",
        )
        .execute(&pool)
        .await
        .unwrap();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        let ts = crate::bjtime::day_start_ts(day) + 30 * 60;
        sqlx::query(
            "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, detail, trigger, elapsed_ms, created_at) \
             VALUES ('r1', 1, 'zepp-step', '2026-12-17', 'checked-in', '', 'schedule', 1500, ?)",
        )
        .bind(ts)
        .execute(&pool)
        .await
        .unwrap();

        let find = |day: &str| {
            let pool = pool.clone();
            let filter = Filter {
                section: "runs".into(),
                day: day.into(),
                ..Filter::default()
            }
            .normalize()
            .unwrap();
            async move { report(&pool, &filter).await.unwrap() }
        };
        // 用户报表应带“注册来源”列，并按邀请码/套餐/管理员派生中文来源
        sqlx::raw_sql(
            "INSERT INTO tenants (id,email,password_hash,plan,is_admin,created_at) VALUES
               (2,'invitee@example.com','x','invite',0,0),
               (3,'admin@example.com','x','invite',1,0);
             INSERT INTO invites (code_hash,created_by,created_at,expires_at,used_by,used_at)
               VALUES ('h',3,0,0,2,0);",
        )
        .execute(&pool)
        .await
        .unwrap();
        let users = report(
            &pool,
            &Filter {
                section: "users".into(),
                ..Filter::default()
            }
            .normalize()
            .unwrap(),
        )
        .await
        .unwrap();
        let headers = users.headers;
        let source_col = headers.iter().position(|h| *h == "注册来源").unwrap();
        let source_of = |email: &str| {
            users
                .rows
                .iter()
                .find(|r| r.cells[0] == email)
                .map(|r| r.cells[source_col].clone())
                .unwrap()
        };
        assert_eq!(source_of("u@example.com"), "开放注册");
        assert_eq!(source_of("invitee@example.com"), "邀请注册");
        assert_eq!(source_of("admin@example.com"), "管理员创建");

        let hits = find("2026-12-17").await;
        assert_eq!(hits.total, 1);
        assert_eq!(hits.rows[0].cells[0], "2026-12-17 00:30 北京时间");
        assert_eq!(hits.rows[0].cells[4], "签到成功");
        assert_eq!(hits.rows[0].cells[5], "1.5 秒");
        assert_eq!(hits.rows[0].cells[6], "定时");
        assert_eq!(find("2026-12-16").await.total, 0);
    }
}
