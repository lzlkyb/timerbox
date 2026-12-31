use super::*;
use axum::{Json, extract::rejection::JsonRejection};
use chrono::{Datelike, Days, TimeZone, Utc};
use serde_json::Value;
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/web/workspace", get(workspace))
        .route("/web/trigger", post(trigger))
        .route("/web/commands/{id}", get(command))
        .route("/web/issues/ack", post(ack))
        .layer(middleware::map_response(|mut res: Response| async move {
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }))
}

type Error = (StatusCode, Json<Value>);
type Reply = Result<Json<Value>, Error>;
fn error(code: StatusCode, message: &str) -> Error {
    (code, Json(json!({"error":message})))
}
fn internal(_: impl std::fmt::Display) -> Error {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "工作台数据处理失败，请稍后重试",
    )
}
fn session(auth: Result<Auth, Response>) -> Result<Auth, Error> {
    auth.map_err(|res| {
        if res.status().is_redirection() {
            error(StatusCode::UNAUTHORIZED, "请先登录")
        } else {
            internal(res.status())
        }
    })
}

#[derive(Deserialize)]
struct Submission<T> {
    _csrf: String,
    #[serde(flatten)]
    data: T,
}
fn checked<T>(csrf: Csrf, body: Result<Json<Submission<T>>, JsonRejection>) -> Result<T, Error> {
    let Json(req) = body.map_err(|_| error(StatusCode::BAD_REQUEST, "请求参数不正确"))?;
    if csrf.0.is_empty() || req._csrf != csrf.0 {
        return Err(error(StatusCode::FORBIDDEN, "页面已过期，请刷新后重试"));
    }
    Ok(req.data)
}

#[derive(sqlx::FromRow)]
struct ScheduledTask {
    #[sqlx(flatten)]
    task: crate::models::Task,
    schedule_version: i64,
    overridden: bool,
    zepp_account_id: Option<String>,
}

fn status(outcome: &str) -> &'static str {
    match outcome {
        "checked-in" | "already-checked-in" | "success" | "checked" => "ok",
        "skipped" => "skip",
        "retryable" | "deferred" | "pending" | "unconfirmed" | "needs-verification"
        | "uncertain" => "pending",
        _ => "error",
    }
}

// 上游诊断和设备回执可能带请求头，工作台不回显这类整段文本。
pub(super) fn detail(text: &str) -> &str {
    let lower = text.to_ascii_lowercase();
    if [
        "token",
        "authorization",
        "bearer",
        "password",
        "cookie",
        "secret",
        "api_key",
        "api-key",
        "apikey",
        "sk-",
        "密码",
        "令牌=",
        "密钥=",
        "://",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        "详情含敏感信息，已隐藏"
    } else {
        text
    }
}

// 只投影读数，不能把 balance_json 里的账号标识、审计字段等原样返回。
fn balance(v: &Value) -> Option<Value> {
    if let Ok(b) = serde_json::from_value::<crate::readings::BalanceReading>(v["balance"].clone()) {
        return Some(
            json!({"before":b.before,"after":b.after,"reward":b.reward,"delayed":b.delayed,
            "remaining_quota":b.remaining_quota,"available_magicubes":b.available_magicubes,"used_quota":b.used_quota,
            "credits":b.credits.map(|c| json!({"remaining":c.remaining})),
            "today_usd":b.today_usd,"month_usd":b.month_usd,"ledger_usd":b.ledger_usd}),
        );
    }
    if let Some(steps) = v["steps"].as_u64() {
        return Some(json!({"steps":steps,"before_steps":v["reading"]["before"].as_u64()}));
    }
    v["quota"].as_u64().map(|q| json!({"quota":q}))
}

/// 电脑不会上报下一次调度值，只估算计划时点。使用任务时区，跳过夏令时缺口。
fn planned_time(times: &[String], days: &[u64], zone: &str, now: i64) -> Option<i64> {
    let zone: chrono_tz::Tz = zone.parse().ok()?;
    let today = zone.timestamp_opt(now, 0).single()?.date_naive();
    for offset in 0..=14 {
        let date = today + Days::new(offset);
        if !days.is_empty() && !days.contains(&u64::from(date.weekday().num_days_from_sunday())) {
            continue;
        }
        for time in times {
            let at = date.and_time(chrono::NaiveTime::parse_from_str(time, "%H:%M").ok()?);
            if let Some(next) = zone.from_local_datetime(&at).earliest()
                && next.timestamp() > now
            {
                return Some(next.timestamp());
            }
        }
    }
    None
}

async fn workspace(State(state): State<AppState>, auth: Result<Auth, Response>) -> Reply {
    let auth = session(auth)?;
    load(&state, &auth).await.map(Json).map_err(internal)
}

async fn load(state: &AppState, auth: &Auth) -> anyhow::Result<Value> {
    let pool = &state.pool;
    let tenant = auth.tenant;
    let repo = TenantRepo::new(pool, tenant);
    let now = Utc::now().timestamp();
    let devices = repo.devices().await?;
    let online = |d: &crate::models::Device| d.last_seen_at.is_some_and(|at| at > now - 120);
    let devices_json: Vec<_> = devices
        .iter()
        .map(|d| {
            json!({"id":d.id,"name":d.name,
        "online":online(d),"last_seen_at":d.last_seen_at})
        })
        .collect();
    // 版本与当前排期必须同一次读取，否则保存时可能误覆盖并发修改。
    let rows = sqlx::query_as::<_, ScheduledTask>(
        "SELECT t.local_id,t.kind,t.name,t.executor,t.enabled,t.schedule_json,t.next_run_at,
         t.timezone,t.template_id,t.connection_local_id,t.cloud_capable,t.updated_at,t.paused,
         t.device_id,d.name AS device_name,t.zepp_account_id,t.schedule_version,
         t.web_source_schedule IS NOT NULL AS overridden FROM tasks t
         LEFT JOIN devices d ON d.tenant_id=t.tenant_id AND d.id=t.device_id
         WHERE t.tenant_id=? ORDER BY d.name,t.name,t.local_id",
    )
    .bind(tenant.0)
    .fetch_all(pool)
    .await?;
    let name = task_names(rows.iter().map(|row| &row.task));
    let credentials = crate::credentials::list(pool, tenant).await?;
    let bindings: HashMap<_, _> = credentials
        .iter()
        .enumerate()
        .map(|(i, c)| ((c.device_id, c.kind.as_str(), c.subject.as_str()), i))
        .collect();
    let creds: Vec<_> = credentials.iter().map(|c| json!({"device":c.device_id,"kind":c.kind,"fingerprint":c.fingerprint,
        "subject":c.subject,"label":c.label,"origin":crate::credentials::normalize_origin(&c.origin).unwrap_or_default(),"created_at":c.created_at})).collect();
    let history = repo.runs(200).await?;
    let mut latest = HashMap::new();
    for r in &history {
        latest
            .entry((r.device_id, r.task_local_id.as_str()))
            .or_insert(r);
    }
    let mut daily_bindings = HashMap::new();
    let tasks: Vec<_> = rows.iter().map(|row| {
        let t = &row.task;
        let schedule: Value = serde_json::from_str(&t.schedule_json).unwrap_or_default();
        let mut times: Vec<_> = schedule["times"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .filter_map(|s| chrono::NaiveTime::parse_from_str(s.trim(), "%H:%M").ok())
            .map(|t| t.format("%H:%M").to_string()).collect();
        times.sort_unstable(); times.dedup();
        let weekdays: Vec<_> = schedule["weekdays"].as_array().into_iter().flatten().filter_map(Value::as_u64).filter(|d| *d < 7).collect();
        let next = if t.executor=="cloud" {t.next_run_at} else {planned_time(&times,&weekdays,&t.timezone,now)};
        let daily = crate::daily::Site::from_kind(&t.kind);
        if daily.is_some() {
            daily_bindings.insert((t.device_id, t.local_id.as_str()), t.connection_local_id.as_deref());
        }
        let (kind,subject) = crate::credentials::key_for(&t.kind,t.connection_local_id.as_deref(),&t.local_id,row.zepp_account_id.as_deref());
        let index = bindings.get(&(t.device_id,kind.as_str(),subject.as_str())).copied();
        let binding = index.map(|i| &credentials[i]);
        let last = latest.get(&(t.device_id,t.local_id.as_str()));
        let site = daily.map(|s| s.origin().trim_start_matches("https://").to_owned())
            .or_else(|| (t.kind=="zepp-step").then(|| "zepp".to_owned()))
            .or_else(|| binding.and_then(|c| url::Url::parse(&c.origin).ok()?.host_str().map(str::to_owned)))
            .or_else(|| last.and_then(|r| r.site.clone())).unwrap_or_default();
        let account = binding.map(|c| c.label.as_str()).filter(|s| !s.is_empty())
            .or_else(|| last.and_then(|r| r.account.as_deref())).unwrap_or_default();
        json!({"device":t.device_id,"task":t.local_id,"name":t.name,"device_name":t.device_name,
            "kind":t.kind,"site":site,"account":account,"bound":binding.is_some(),"credential_index":index,"executor":t.executor,
            "enabled":t.enabled,"paused":t.paused,"online":devices.iter().any(|d| Some(d.id)==t.device_id && online(d)),
            "times":times,"weekdays":weekdays,"timezone":t.timezone,"next_run_at":next,
            "expected":row.schedule_version,"overridden":row.overridden})
    }).collect();
    let jobs = crate::executor::recent_jobs(pool, tenant, 100).await?;
    let acks: HashMap<(String,String),i64> = sqlx::query_as::<_,(String,String,i64)>(
        "SELECT kind,ref_id,acked_at FROM issue_acks WHERE tenant_id=? AND ref_id IN (SELECT value FROM json_each(?))")
        .bind(tenant.0).bind(serde_json::to_string(&history.iter().map(|r| &r.id).chain(jobs.iter().map(|j| &j.id)).collect::<Vec<_>>())?)
        .fetch_all(pool).await?.into_iter().map(|(k,id,at)| ((k,id),at)).collect();
    // runs 只有云端执行器写入。本机回执在 commands 中，不能按任务当前的执行位置推断历史。
    let runs: Vec<_> = history.iter().map(|r| {
        // 只投影与当前绑定是否一致，账号标识本身不送到网页。
        let readings = r.balance_json.as_deref().and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let current_binding = daily_bindings.get(&(r.device_id, r.task_local_id.as_str())).and_then(|current| {
            let readings = readings.as_ref()?;
            let recorded = readings["binding_id"].as_str();
            (current.is_some() || recorded.is_some()).then_some(*current == recorded)
        });
        let outcome = crate::labels::outcome_label(&r.outcome);
        let label = if outcome == r.outcome { if r.outcome == "pending" {"待处理"} else {"未知结果"} } else { &outcome };
        json!({"id":r.id,"cloud":true,"device":r.device_id,"task":r.task_local_id,"name":name(r.device_id,&r.task_local_id),
            "site":r.site.as_deref().unwrap_or_default(),"account":r.account.as_deref().unwrap_or_default(),"day":r.business_day,
            "outcome":label,"status":status(&r.outcome),"detail":detail(&r.detail),"trigger":r.trigger,
            "elapsed_ms":r.elapsed_ms,"created_at":r.created_at,"balance":readings.as_ref().and_then(balance),"current_binding":current_binding,
            "acked_at":acks.get(&("run".into(),r.id.clone()))})
    }).collect();
    let jobs: Vec<_> = jobs.iter().map(|j| json!({"id":j.id,"device":j.device_id,"task":j.task_local_id,
        "name":name(j.device_id,&j.task_local_id),"kind":j.kind,"day":j.business_day,"status":j.status,
        "status_label":crate::labels::job_status_label(&j.status),"attempts":j.attempts,"run_at":j.run_at,
        "trigger":j.trigger,"detail":detail(&j.detail),"updated_at":j.updated_at,"acked_at":acks.get(&("job".into(),j.id.clone()))})).collect();
    let membership = crate::web_billing::status_value(state,tenant).await.ok().map(|m| json!({
        "tier":m["tier"],"name":m["name"],"status":m["status"],"current_period_end":m["current_period_end"],
        "suspended":m["suspended"],"membership_enabled":m["membership_enabled"],"usage":m["usage"],"entitlements":m["entitlements"],"trial":m["trial"]}));
    let commands: Vec<_> = device::recent_commands(pool, tenant, 20)
        .await?
        .iter()
        .map(|c| command_value(c, now))
        .collect();
    let unread = crate::notices::counts(pool, tenant.0).await?.unread;
    Ok(
        json!({"tasks":tasks,"runs":runs,"devices":devices_json,"jobs":jobs,"creds":creds,"commands":commands,
        "email":auth.email,"is_admin":auth.is_admin,"membership":membership,"unread_notices":unread,
        "bindings":{"devices":devices.len(),"online":devices.iter().filter(|d| online(d)).count(),"credentials":creds.len()}}),
    )
}

#[derive(Deserialize)]
struct Target {
    device: i64,
    task: String,
}

async fn trigger(
    State(state): State<AppState>,
    auth: Result<Auth, Response>,
    csrf: Csrf,
    body: Result<Json<Submission<Target>>, JsonRejection>,
) -> Reply {
    use crate::executor::Trigger;
    let tenant = session(auth)?.tenant;
    let Target { device, task } = checked(csrf, body)?;
    let missing = || error(StatusCode::NOT_FOUND, "这台设备上没有这个任务");
    let mut tx = state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    let (executor, enabled, paused) = sqlx::query_as::<_,(String,bool,bool)>(
        "SELECT executor,enabled,paused FROM tasks WHERE tenant_id=? AND device_id=? AND local_id=?")
        .bind(tenant.0).bind(device).bind(&task).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
    if !enabled || paused {
        return Err(error(StatusCode::CONFLICT, "任务已停用或暂停"));
    }
    if executor == "local" {
        let (id, queued) = device::enqueue_in(&mut tx, tenant, device, &task)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        return Ok(Json(
            json!({"kind":"device","command_id":id,"status":if queued {"queued"} else {"already_queued"}}),
        ));
    }
    // 云端执行器自行开启写事务，并再次校验任务和额度。
    tx.rollback().await.map_err(internal)?;
    let status = match crate::executor::trigger(&state.pool, tenant, device, &task)
        .await
        .map_err(internal)?
    {
        Trigger::Queued => {
            state.scheduler_wake.notify_one();
            "queued"
        }
        Trigger::AlreadyQueued => "already_queued",
        Trigger::AlreadyDone => "already_done",
        Trigger::QuotaFull => {
            return Err(error(
                StatusCode::TOO_MANY_REQUESTS,
                "今天的云端执行次数已用完",
            ));
        }
        Trigger::NotCloud => return Err(missing()),
        Trigger::Paused => return Err(error(StatusCode::CONFLICT, "任务已暂停")),
    };
    Ok(Json(json!({"kind":"cloud","status":status})))
}

async fn command(
    State(state): State<AppState>,
    auth: Result<Auth, Response>,
    Path(id): Path<String>,
) -> Reply {
    let tenant = session(auth)?.tenant;
    let c = sqlx::query_as::<_, crate::models::CommandRow>(
        "SELECT id,device_id,task_local_id,detail,created_at,done_at,status
         FROM commands WHERE tenant_id=? AND id=?",
    )
    .bind(tenant.0)
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal)?
    .ok_or_else(|| error(StatusCode::NOT_FOUND, "没有这条设备命令"))?;
    Ok(Json(command_value(&c, Utc::now().timestamp())))
}

fn command_value(c: &crate::models::CommandRow, now: i64) -> Value {
    // 离线设备没有心跳来落库过期状态，读取时沿用心跳的十分钟期限。
    let status = if c.status == "pending" && c.created_at < now - 600 {
        "expired"
    } else {
        &c.status
    };
    json!({
        "id": c.id, "device": c.device_id, "task": c.task_local_id, "status": status,
        "status_label": crate::labels::command_status_label(status), "detail": detail(&c.detail),
        "created_at": c.created_at, "done_at": c.done_at
    })
}

#[derive(Deserialize)]
struct Ack {
    items: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    kind: String,
    id: String,
}

async fn ack(
    State(state): State<AppState>,
    auth: Result<Auth, Response>,
    csrf: Csrf,
    body: Result<Json<Submission<Ack>>, JsonRejection>,
) -> Reply {
    let tenant = session(auth)?.tenant;
    let items = checked(csrf, body)?.items;
    if !(1..=200).contains(&items.len())
        || items
            .iter()
            .any(|i| !matches!(i.kind.as_str(), "run" | "job") || i.id.trim().is_empty())
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "请选择 1 至 200 条执行或作业异常",
        ));
    }
    let mut tx = state.pool.begin().await.map_err(internal)?;
    let now = Utc::now().timestamp();
    let mut acked = 0;
    for item in items {
        let sql = if item.kind == "run" {
            "INSERT OR IGNORE INTO issue_acks(tenant_id,kind,ref_id,acked_at)
             SELECT tenant_id,'run',id,? FROM runs WHERE tenant_id=? AND id=?
             AND outcome NOT IN ('checked-in','already-checked-in','success','checked','skipped')"
        } else {
            "INSERT OR IGNORE INTO issue_acks(tenant_id,kind,ref_id,acked_at)
             SELECT tenant_id,'job',id,? FROM cloud_jobs WHERE tenant_id=? AND id=?
             AND status IN ('failed','needs_auth','uncertain')"
        };
        acked += sqlx::query(sql)
            .bind(now)
            .bind(tenant.0)
            .bind(item.id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?
            .rows_affected();
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"acked":acked})))
}
