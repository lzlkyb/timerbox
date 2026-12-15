use super::*;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

/// 一轮同时投递的通知条数。投递是网络 IO（SMTP 一条可能十几秒），逐条 await
/// 会让一条慢通知把后面排队的全拖到下一轮。
const DELIVER_CONCURRENCY: usize = 4;

pub(super) const MAX_ATTEMPTS: i64 = 5;

/// SMTP 握手与投递最快也要几秒：lettre 的同步 transport 不能跑在 async worker 上，
/// 否则一个慢邮箱会把整个运行时拖住。并发同样压到 2 个，多余的排队。
const SMTP_CONCURRENCY: usize = 2;
static SMTP_SLOTS: Semaphore = Semaphore::const_new(SMTP_CONCURRENCY);

async fn send_smtp(channel: &ChannelConfig, message: Message) -> Result<()> {
    let channel = channel.clone();
    let permit = SMTP_SLOTS
        .acquire()
        .await
        .map_err(|_| anyhow!("SMTP 队列不可用"))?;
    tokio::task::spawn_blocking(move || -> Result<()> {
        let _permit = permit;
        transport(&channel)?
            .send(&message)
            .map_err(|e| anyhow!("SMTP 投递失败：{e}"))?;
        Ok(())
    })
    .await
    .map_err(|e| anyhow!("SMTP 投递任务异常: {e}"))?
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Notification {
    pub id: String,
    #[serde(skip)]
    pub tenant_id: i64,
    pub level: String,
    pub dedup: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub attempts: i64,
    pub next_at: i64,
    pub created_at: i64,
    pub sent_at: Option<i64>,
    pub last_error: String,
}

/// 距免打扰结束还有多少秒；不在免打扰里返回 0。
pub(super) fn quiet_hold(cfg: &ChannelConfig, now_minutes: u32) -> i64 {
    let (Some(start), Some(end)) = (parse_hhmm(&cfg.quiet_start), parse_hhmm(&cfg.quiet_end))
    else {
        return 0;
    };
    if start == end {
        return 0;
    }
    let inside = if start < end {
        now_minutes >= start && now_minutes < end
    } else {
        // 跨午夜：23:00 → 08:00
        now_minutes >= start || now_minutes < end
    };
    if !inside {
        return 0;
    }
    let until_end = (end as i64 - now_minutes as i64).rem_euclid(1440);
    until_end * 60
}

pub(super) async fn quiet_hold_for_tenant(
    conn: &mut sqlx::SqliteConnection,
    keys: &Keyring,
    tenant: TenantId,
) -> Result<i64> {
    let channels = enabled_channels(conn, keys, tenant).await?;
    let now = Utc::now();
    let hold = channels
        .iter()
        .map(|(_, cfg)| {
            let tz: chrono_tz::Tz = cfg.timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
            let local = now.with_timezone(&tz);
            quiet_hold(cfg, local.hour() * 60 + local.minute())
        })
        .max()
        .unwrap_or(0);
    Ok(hold)
}

/// 排一条通知。同一去重键在队列里只会有一条。返回是否真的排上了。
pub async fn enqueue(
    pool: &SqlitePool,
    keys: &Keyring,
    tenant: TenantId,
    level: &str,
    dedup: &str,
    title: &str,
    body: &str,
) -> Result<bool> {
    let mut conn = pool.acquire().await?;
    enqueue_on(&mut conn, keys, tenant, level, dedup, title, body).await
}

pub(crate) async fn enqueue_on(
    conn: &mut sqlx::SqliteConnection,
    keys: &Keyring,
    tenant: TenantId,
    level: &str,
    dedup: &str,
    title: &str,
    body: &str,
) -> Result<bool> {
    let hold = quiet_hold_for_tenant(conn, keys, tenant).await?;
    let now = Utc::now().timestamp();
    // 已发送的同日结论也去重。只跳过重复事件，其他写入错误交由调用方回滚。
    let done = sqlx::query(
        "INSERT INTO notifications \
         (id, tenant_id, level, dedup, title, body, status, attempts, next_at, created_at) \
         SELECT ?, ?, ?, ?, ?, ?, 'queued', 0, ?, ? WHERE NOT EXISTS ( \
           SELECT 1 FROM notifications WHERE tenant_id = ? AND dedup = ? \
             AND status IN ('queued', 'sent'))",
    )
    .bind(format!("{}{}", crate::auth::random_token(8), now))
    .bind(tenant.0)
    .bind(level)
    .bind(dedup)
    .bind(title.chars().take(120).collect::<String>())
    .bind(body.chars().take(600).collect::<String>())
    .bind(now + hold)
    .bind(now)
    .bind(tenant.0)
    .bind(dedup)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(done == 1)
}

pub(super) fn webhook_body(cfg: &ChannelConfig, n: &Notification) -> Value {
    let text = format!("{}\n{}", n.title, n.body);
    match cfg.format.as_str() {
        "wecom" => json!({"msgtype": "text", "text": {"content": text}}),
        "dingtalk" => json!({"msgtype": "text", "text": {"content": text}}),
        "feishu" => json!({"msg_type": "text", "content": {"text": text}}),
        _ => json!({
            "title": n.title,
            "text": n.body,
            "level": n.level,
            "dedup": n.dedup,
            "created_at": n.created_at,
        }),
    }
}

pub(super) fn build_message(cfg: &ChannelConfig, n: &Notification) -> Result<Message> {
    Ok(Message::builder()
        .from(cfg.from.trim().parse().context("发件地址格式不对")?)
        .to(cfg.to.trim().parse().context("收件地址格式不对")?)
        .subject(n.title.chars().take(120).collect::<String>())
        .body(format!("{}\n\n—— TimerBox 云端", n.body))?)
}

pub(super) fn transport(cfg: &ChannelConfig) -> Result<SmtpTransport> {
    let creds = Credentials::new(cfg.username.clone(), cfg.password.clone());
    Ok(match cfg.security.as_str() {
        "tls" => SmtpTransport::relay(&cfg.host)?
            .port(cfg.port)
            .credentials(creds)
            .build(),
        "starttls" => SmtpTransport::starttls_relay(&cfg.host)?
            .port(cfg.port)
            .credentials(creds)
            .build(),
        _ => SmtpTransport::builder_dangerous(&cfg.host)
            .port(cfg.port)
            .credentials(creds)
            .build(),
    })
}

pub(super) async fn deliver(
    cfg: &Config,
    kind: &str,
    channel: &ChannelConfig,
    n: &Notification,
) -> Result<()> {
    match kind {
        KIND_WEBHOOK => {
            let (client, url) = http::client_for(&channel.url, cfg.allow_private_sites).await?;
            let res = client
                .post(url)
                .json(&webhook_body(channel, n))
                .send()
                .await?;
            if res.status().is_success() {
                Ok(())
            } else {
                bail!("Webhook 返回 {}", res.status())
            }
        }
        KIND_SMTP => {
            let message = build_message(channel, n)?;
            send_smtp(channel, message).await
        }
        _ => bail!("不支持的通知渠道"),
    }
}

/// 投递单条通知并回写结果。返回是否发出去了。
async fn deliver_one(
    pool: &SqlitePool,
    cfg: &Config,
    n: &Notification,
    channels: &[(String, ChannelConfig)],
) -> Result<bool> {
    if channels.is_empty() {
        finish(pool, &n.id, "failed", "没有启用的通知渠道").await?;
        return Ok(false);
    }
    let mut sent = false;
    let mut last_error = String::new();
    for (kind, channel) in channels {
        if n.level == "info" && !channel.notify_success {
            continue;
        }
        match deliver(cfg, kind, channel, n).await {
            Ok(()) => {
                sent = true;
                break;
            }
            Err(e) => last_error = e.to_string(),
        }
    }
    if sent {
        let now = Utc::now().timestamp();
        sqlx::query(
            "UPDATE notifications SET status = 'sent', sent_at = ?, last_error = '' WHERE id = ?",
        )
        .bind(now)
        .bind(&n.id)
        .execute(pool)
        .await?;
        return Ok(true);
    }
    if n.attempts + 1 >= MAX_ATTEMPTS {
        let reason = if last_error.is_empty() {
            "没有渠道接收这类通知".to_string()
        } else {
            last_error.chars().take(200).collect()
        };
        finish(pool, &n.id, "failed", &reason).await?;
    } else {
        // 10 分钟递增退避
        let next = Utc::now().timestamp() + 600 * (n.attempts + 1);
        sqlx::query(
            "UPDATE notifications SET attempts = attempts + 1, next_at = ?, last_error = ? \
             WHERE id = ?",
        )
        .bind(next)
        .bind(last_error.chars().take(200).collect::<String>())
        .bind(&n.id)
        .execute(pool)
        .await?;
    }
    Ok(false)
}

/// 投递到期的通知。返回本轮发出的条数。
///
/// 至多 [`DELIVER_CONCURRENCY`] 条同时投递；同一租户的启用渠道在一轮里只查一次、
/// 只解一次密，不用每条通知都重新走一遍数据库与解密。
pub async fn deliver_pending(pool: &SqlitePool, keys: &Keyring, cfg: &Config) -> Result<usize> {
    deliver_batch(pool, keys, cfg, None).await
}

pub(super) async fn deliver_batch(
    pool: &SqlitePool,
    keys: &Keyring,
    cfg: &Config,
    workers: Option<&crate::workers::Workers>,
) -> Result<usize> {
    let now = Utc::now().timestamp();
    let due: Vec<Notification> = sqlx::query_as(
        "SELECT id, tenant_id, level, dedup, title, body, status, attempts, next_at, created_at, \
                sent_at, last_error \
         FROM notifications WHERE status = 'queued' AND next_at <= ? ORDER BY next_at LIMIT 20",
    )
    .bind(now)
    .fetch_all(pool)
    .await?;
    if due.is_empty() {
        return Ok(0);
    }

    let mut channel_cache: HashMap<i64, Vec<(String, ChannelConfig)>> = HashMap::new();
    let mut tenant_ids: Vec<i64> = due.iter().map(|n| n.tenant_id).collect();
    tenant_ids.sort_unstable();
    tenant_ids.dedup();
    for tenant_id in tenant_ids {
        let channels = enabled_channels(pool, keys, TenantId(tenant_id)).await?;
        channel_cache.insert(tenant_id, channels);
    }
    let slots = Arc::new(Semaphore::new(DELIVER_CONCURRENCY));
    let cfg = Arc::new(cfg.clone());
    let mut tasks = JoinSet::new();
    for n in due {
        let channels = channel_cache.get(&n.tenant_id).cloned().unwrap_or_default();
        let pool = pool.clone();
        let cfg = Arc::clone(&cfg);
        let slots = Arc::clone(&slots);
        tasks.spawn(async move {
            let _permit = slots.acquire_owned().await.ok();
            deliver_one(&pool, &cfg, &n, &channels).await
        });
    }

    let mut sent_count = 0;
    let mut first_error = None;
    while let Some(joined) = tasks.join_next().await {
        // 等其他投递落库再退出，避免一条失败取消了同批已发送的通知。
        if let Some(workers) = workers {
            workers.progress(crate::workers::Worker::Notify);
        }
        match joined {
            Ok(Ok(sent)) => sent_count += usize::from(sent),
            Ok(Err(e)) => {
                first_error.get_or_insert(e);
            }
            Err(e) => {
                first_error.get_or_insert_with(|| anyhow!("通知投递任务异常: {e}"));
            }
        }
    }
    first_error.map_or(Ok(sent_count), Err)
}

pub(super) async fn finish(pool: &SqlitePool, id: &str, status: &str, reason: &str) -> Result<()> {
    sqlx::query("UPDATE notifications SET status = ?, last_error = ? WHERE id = ?")
        .bind(status)
        .bind(reason.chars().take(200).collect::<String>())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn recent(pool: &SqlitePool, tenant: TenantId, limit: i64) -> Result<Vec<Notification>> {
    let rows = sqlx::query_as::<_, Notification>(
        "SELECT id, tenant_id, level, dedup, title, body, status, attempts, next_at, created_at, \
                sent_at, last_error \
         FROM notifications WHERE tenant_id = ? ORDER BY created_at DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 系统邮件：注册验证码等平台自己发的信，与租户渠道无关。
pub async fn send_system_mail(cfg: &Config, to: &str, subject: &str, body: &str) -> Result<()> {
    let smtp = cfg
        .smtp
        .as_ref()
        .ok_or_else(|| anyhow!("管理员还没有配置系统发信邮箱"))?;
    let channel = ChannelConfig {
        host: smtp.host.clone(),
        port: smtp.port,
        username: smtp.username.clone(),
        password: smtp.password.clone(),
        from: smtp.from.clone(),
        to: to.to_string(),
        security: smtp.security.clone(),
        ..Default::default()
    };
    let n = Notification {
        id: String::new(),
        tenant_id: 0,
        level: "alert".into(),
        dedup: "system".into(),
        title: subject.chars().take(120).collect(),
        body: body.chars().take(2000).collect(),
        status: "queued".into(),
        attempts: 0,
        next_at: 0,
        created_at: Utc::now().timestamp(),
        sent_at: None,
        last_error: String::new(),
    };
    deliver(cfg, KIND_SMTP, &channel, &n).await
}

/// 「发送测试」：不排队，直接投一次，让用户马上知道渠道通不通。
pub async fn send_test(
    pool: &SqlitePool,
    keys: &Keyring,
    cfg: &Config,
    tenant: TenantId,
    kind: &str,
) -> Result<()> {
    let channels = enabled_channels(pool, keys, tenant).await?;
    let (_, channel) = channels
        .into_iter()
        .find(|(k, _)| k == kind)
        .ok_or_else(|| anyhow!("这个渠道还没配置或已停用"))?;
    let n = Notification {
        id: String::new(),
        tenant_id: tenant.0,
        level: "alert".into(),
        dedup: "test".into(),
        title: "TimerBox 测试通知".into(),
        body: "如果你收到这条消息，说明通知渠道配置正确。".into(),
        status: "queued".into(),
        attempts: 0,
        next_at: 0,
        created_at: Utc::now().timestamp(),
        sent_at: None,
        last_error: String::new(),
    };
    deliver(cfg, kind, &channel, &n).await
}
