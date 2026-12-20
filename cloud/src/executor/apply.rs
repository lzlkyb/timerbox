use super::*;

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;

/// 全局站点配额：同一站点一天最多被云端打多少次，管理员可以整体暂停。
pub(super) async fn site_guard(pool: &SqlitePool, origin: &str) -> Result<Option<Verdict>> {
    let site = url::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    if site.is_empty() {
        return Ok(None);
    }
    // 先取得写锁，避免读完限额再升级锁时与其他预留冲突。
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let limit: Option<(i64, String)> =
        sqlx::query_as("SELECT daily_cap, status FROM site_limits WHERE site = ?")
            .bind(&site)
            .fetch_optional(&mut *tx)
            .await?;
    let (cap, status) = limit.unwrap_or((200, "open".to_string()));
    if status == "paused" {
        return Ok(Some(Verdict::Failed {
            detail: "站点已被暂停云端访问".into(),
        }));
    }
    // 所有租户共享 UTC 日窗口。一次放行消耗一次额度，超时也可能已访问站点。
    let reserved = sqlx::query(
        "INSERT INTO site_daily_usage (site, day, used) SELECT ?, date('now'), 1 WHERE ? > 0 \
         ON CONFLICT(site) DO UPDATE SET day = excluded.day, \
           used = CASE WHEN day = excluded.day THEN used + 1 ELSE 1 END \
         WHERE day <> excluded.day OR used < ?",
    )
    .bind(&site)
    .bind(cap)
    .bind(cap)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    if reserved == 0 {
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
        Verdict::Already { detail, balance } => (
            "done",
            Some(("already-checked-in", detail.clone(), balance.clone(), None)),
            None,
        ),
        Verdict::NeedsAuth { detail } => (
            "needs_auth",
            Some(("needs-auth", detail.clone(), None, None)),
            None,
        ),
        Verdict::ReadbackFailed { detail, balance } => (
            "failed",
            Some(("failed", detail.clone(), Some(balance.clone()), None)),
            None,
        ),
        Verdict::Failed { detail } => {
            ("failed", Some(("failed", detail.clone(), None, None)), None)
        }
        Verdict::AuditPending { detail, balance } => (
            "uncertain",
            Some(("uncertain", detail.clone(), Some(balance.clone()), None)),
            None,
        ),
        Verdict::Uncertain { detail } => (
            "uncertain",
            Some(("uncertain", detail.clone(), None, None)),
            None,
        ),
        // 任务已停用：作业到此为止，不写运行记录也不通知（用户主动停的，不算失败）
        Verdict::Skipped { .. } => ("failed", None, None),
        // 按任务规则跳过（上限 / 目标已达成 / 最小间隔）：写一条 skipped 记录，不算失败
        Verdict::SkippedByRule { detail, balance } => (
            "done",
            Some(("skipped", detail.clone(), balance.clone(), None)),
            None,
        ),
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
    let outcome_label = run.as_ref().map(|r| r.0).unwrap_or("-");
    let mut tx = pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE cloud_jobs SET status = ?, run_at = ?, detail = ?, updated_at = ? \
         WHERE id = ? AND status = 'running' AND attempts = ?",
    )
    .bind(status)
    .bind(run_at)
    .bind(&detail_for_job)
    .bind(now)
    .bind(&job.id)
    .bind(job.attempts)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    anyhow::ensure!(updated == 1, "作业 {} 的认领已失效", job.id);
    let run_recorded = run.is_some();
    if let Some((outcome, detail, balance, retry_after)) = run {
        write_run(
            &mut tx,
            job,
            outcome,
            &detail,
            balance.as_ref(),
            retry_after,
            elapsed_ms,
        )
        .await?;
        // 通知里的原因要用**这一次**的结论：作业是执行前取出的那行，`job.detail`
        // 还是上一次留下的
        // 回读失败的诊断包含用户步数，外部通知只提示用户查看日志。
        let notification = if matches!(verdict, Verdict::ReadbackFailed { .. }) {
            "回读校验未通过，请在执行日志查看详情"
        } else if matches!(verdict, Verdict::SkippedByRule { .. }) {
            "按任务规则跳过，不算失败"
        } else {
            &detail
        };
        crate::events::after_run_on(&mut tx, keys, job, outcome, notification).await?;
    }
    tx.commit().await?;
    // 推荐奖励有效条件：被邀请人首次完成一次云端任务即达成（方案 §3.11）。
    // 只在作业首次完成（本次有运行记录、状态 done）时尝试；失败只记日志，不影响作业结果。
    if status == "done" && run_recorded {
        if let Err(e) = crate::membership_referral::on_cloud_task_done(
            pool,
            crate::models::TenantId(job.tenant_id),
            now,
        )
        .await
        {
            tracing::warn!(
                "推荐关系达成（云端任务完成）处理失败 tenant={}: {e:#}",
                job.tenant_id
            );
        }
    }
    // 日志在提交之后写：落库失败时只留上面的 error，不出现「已完成」的假记录。
    if status == "done" {
        tracing::info!(
            "作业 {} 完成 tenant={} task={} day={} trigger={} status={} outcome={} elapsed_ms={} detail={}",
            job.id,
            job.tenant_id,
            job.task_local_id,
            job.business_day,
            job.trigger,
            status,
            outcome_label,
            elapsed_ms,
            detail_for_job
        );
    } else {
        tracing::warn!(
            "作业 {} 未成功 tenant={} task={} day={} trigger={} status={} outcome={} elapsed_ms={} detail={}",
            job.id,
            job.tenant_id,
            job.task_local_id,
            job.business_day,
            job.trigger,
            status,
            outcome_label,
            elapsed_ms,
            detail_for_job
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn write_run(
    conn: &mut sqlx::SqliteConnection,
    job: &Job,
    outcome: &str,
    detail: &str,
    readings: Option<&Value>,
    retry_after: Option<i64>,
    elapsed_ms: i64,
) -> Result<()> {
    let (site, mut account) = match job.kind.as_str() {
        kind if crate::daily::Site::from_kind(kind).is_some() => (
            crate::daily::Site::from_kind(kind)
                .map(|s| s.origin().trim_start_matches("https://").to_string()),
            sqlx::query_scalar(
                "SELECT name FROM tasks WHERE tenant_id=? AND device_id=? AND local_id=?",
            )
            .bind(job.tenant_id)
            .bind(job.device_id)
            .bind(&job.task_local_id)
            .fetch_optional(&mut *conn)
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
            .fetch_optional(&mut *conn)
            .await?;
            row.unwrap_or((None, None))
        }
        _ => (Some("zepp".to_string()), None),
    };
    // 账号别名跟随执行时的授权快照，避免把重新绑定后的标签写进旧记录。
    if let Some(label) = readings.and_then(|v| v["account"].as_str()) {
        account = Some(label.to_owned());
    }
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
    .bind(readings.map(Value::to_string))
    .bind(retry_after)
    .bind(&job.trigger)
    .bind(elapsed_ms)
    .bind(Utc::now().timestamp())
    .execute(conn)
    .await?;
    Ok(())
}
