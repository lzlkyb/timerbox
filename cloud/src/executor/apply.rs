use super::*;

/// 全局站点配额：同一站点一天最多被云端打多少次，管理员可以整体暂停。
pub(super) async fn site_guard(pool: &SqlitePool, origin: &str) -> Result<Option<Verdict>> {
    let site = url::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    if site.is_empty() {
        return Ok(None);
    }
    let limit: Option<(i64, String)> =
        sqlx::query_as("SELECT daily_cap, status FROM site_limits WHERE site = ?")
            .bind(&site)
            .fetch_optional(pool)
            .await?;
    let (cap, status) = limit.unwrap_or((200, "open".to_string()));
    if status == "paused" {
        return Ok(Some(Verdict::Failed {
            detail: "站点已被暂停云端访问".into(),
        }));
    }
    // 站点配额是全局的（所有租户打在同一个站点上的次数），所以按 UTC 日切分：
    // 统一窗口对跨时区的站点才公平，不要跟着某个租户的业务日漂。
    let day_start = Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|d| d.and_utc().timestamp())
        .unwrap_or(0);
    let (used,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM runs WHERE site = ? AND created_at >= ?")
            .bind(&site)
            .bind(day_start)
            .fetch_one(pool)
            .await?;
    if used >= cap {
        return Ok(Some(Verdict::Retry {
            after: 3600,
            detail: "站点今日云端配额已满，稍后再试".into(),
        }));
    }
    Ok(None)
}

pub(super) async fn apply(
    pool: &SqlitePool,
    keys: &Keyring,
    job: &Job,
    verdict: Verdict,
    elapsed_ms: i64,
) -> Result<()> {
    let now = Utc::now().timestamp();
    let (status, run, retry_after) = match &verdict {
        Verdict::Done { detail, balance } => (
            "done",
            Some(("checked-in", detail.clone(), balance.clone(), None)),
            None,
        ),
        Verdict::Already { detail } => (
            "done",
            Some(("already-checked-in", detail.clone(), None, None)),
            None,
        ),
        Verdict::NeedsAuth { detail } => (
            "needs_auth",
            Some(("needs-auth", detail.clone(), None, None)),
            None,
        ),
        Verdict::Failed { detail } => {
            ("failed", Some(("failed", detail.clone(), None, None)), None)
        }
        Verdict::Uncertain { detail } => (
            "uncertain",
            Some(("uncertain", detail.clone(), None, None)),
            None,
        ),
        // 任务已停用：作业到此为止，不写运行记录也不通知（用户主动停的，不算失败）
        Verdict::Skipped { .. } => ("failed", None, None),
        Verdict::Retry { after, detail } => {
            let after = (*after).clamp(60, 3 * 3600);
            if job.attempts >= MAX_ATTEMPTS {
                (
                    "failed",
                    Some(("failed", format!("重试次数用尽：{detail}"), None, None)),
                    None,
                )
            } else {
                ("queued", None, Some(after))
            }
        }
    };
    let run_at = retry_after.map(|a| now + a).unwrap_or(now);
    let detail_for_job = match &run {
        Some((_, detail, _, _)) => detail.clone(),
        None => match &verdict {
            Verdict::Retry { detail, .. } | Verdict::Skipped { detail } => detail.clone(),
            _ => String::new(),
        },
    };
    sqlx::query(
        "UPDATE cloud_jobs SET status = ?, run_at = ?, detail = ?, updated_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(run_at)
    .bind(&detail_for_job)
    .bind(now)
    .bind(&job.id)
    .execute(pool)
    .await?;
    if let Some((outcome, detail, balance, retry_after)) = run {
        write_run(
            pool,
            job,
            outcome,
            &detail,
            balance.as_ref().map(|b| b.to_string()),
            retry_after,
            elapsed_ms,
        )
        .await?;
        // 通知里的原因要用**这一次**的结论：作业是执行前取出的那行，`job.detail`
        // 还是上一次留下的
        crate::events::after_run(pool, keys, job, outcome, &detail).await;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn write_run(
    pool: &SqlitePool,
    job: &Job,
    outcome: &str,
    detail: &str,
    balance_json: Option<String>,
    retry_after: Option<i64>,
    elapsed_ms: i64,
) -> Result<()> {
    let (site, account) = match job.kind.as_str() {
        kind if crate::daily::Site::from_kind(kind).is_some() => (
            crate::daily::Site::from_kind(kind)
                .map(|s| s.origin().trim_start_matches("https://").to_string()),
            sqlx::query_scalar(
                "SELECT name FROM tasks WHERE tenant_id=? AND device_id=? AND local_id=?",
            )
            .bind(job.tenant_id)
            .bind(job.device_id)
            .bind(&job.task_local_id)
            .fetch_optional(pool)
            .await?,
        ),
        "site-checkin" => {
            // 上一条同一条任务的记录：按设备取，别把另一台电脑的站点/账号继承过来
            let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT site, account FROM runs \
                 WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? \
                 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(job.tenant_id)
            .bind(job.device_id)
            .bind(&job.task_local_id)
            .fetch_optional(pool)
            .await?;
            row.unwrap_or((None, None))
        }
        _ => (Some("zepp".to_string()), None),
    };
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, device_id, task_local_id, site, account, business_day, \
         outcome, detail, balance_json, retry_after, trigger, elapsed_ms, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(new_id())
    .bind(job.tenant_id)
    .bind(job.device_id)
    .bind(&job.task_local_id)
    .bind(site)
    .bind(account)
    .bind(&job.business_day)
    .bind(outcome)
    .bind(detail)
    .bind(balance_json)
    .bind(retry_after)
    .bind(&job.trigger)
    .bind(elapsed_ms)
    .bind(Utc::now().timestamp())
    .execute(pool)
    .await?;
    Ok(())
}
