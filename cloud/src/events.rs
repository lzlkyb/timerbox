//! 运行结果 → 通知。把执行器的结论翻译成人话，交给通知队列。
//!
//! 去重键 = 设备 + 任务 + 结论 + 业务日：同一个任务今天失败十次，用户只收到一条。
//! 成功类是 info，只有勾了「成功也通知」的渠道才发；需要人工处理的永远是告警。

use sqlx::SqlitePool;

use crate::crypto::Keyring;
use crate::executor::Job;
use crate::models::TenantId;
use crate::notify;

/// 一次执行结束：把结论排进通知队列。
///
/// `detail` 必须是**这一次**的结论里的原因，由调用方从 `Verdict` 取 —— 不能读
/// `job.detail`：作业是执行前取出的一行，那里躺着的是上一次的原因，甚至可能是空的。
pub async fn after_run(pool: &SqlitePool, keys: &Keyring, job: &Job, outcome: &str, detail: &str) {
    let result = async {
        let mut conn = pool.acquire().await?;
        after_run_on(&mut conn, keys, job, outcome, detail).await
    }
    .await;
    if let Err(e) = result {
        tracing::warn!("通知排队失败: {e:#}");
    }
}

pub(crate) async fn after_run_on(
    conn: &mut sqlx::SqliteConnection,
    keys: &Keyring,
    job: &Job,
    outcome: &str,
    detail: &str,
) -> anyhow::Result<()> {
    let task = &job.task_local_id;
    // 按任务规则跳过（已达单日上限、今日目标已达成、最小间隔未到）是预期行为，
    // 不打扰用户：既不发 info 也不发告警。
    if outcome == "skipped" {
        return Ok(());
    }
    let (level, title, body) = match outcome {
        "checked-in" if job.kind == "zepp-step" => (
            "info",
            format!("刷步完成：{task}"),
            "云端已按计划完成刷步。".into(),
        ),
        "checked-in" => (
            "info",
            format!("签到成功：{task}"),
            "云端已按计划完成签到。".to_string(),
        ),
        "already-checked-in" => (
            "info",
            format!("今天已签到：{task}"),
            "站点显示今天已经签过，云端没有重复提交。".to_string(),
        ),
        "needs-auth" => {
            let (title, body) = needs_auth(&job.kind, task, detail);
            ("alert", title, body)
        }
        "uncertain" => (
            "alert",
            format!("结果待核实：{task}"),
            with_detail(
                "提交后没有拿到可信回执，云端已经停手。为避免重复提交，请到站点确认今天的签到状态",
                detail,
            ),
        ),
        _ => (
            "alert",
            format!("云端执行失败：{task}"),
            with_detail("云端没能完成这次执行", detail),
        ),
    };
    let dedup = format!("{task}:{outcome}:{}", job.business_day);
    let dedup = match job.device_id {
        Some(device) => format!("{device}:{dedup}"),
        None => dedup,
    };
    notify::enqueue_on(
        conn,
        keys,
        TenantId(job.tenant_id),
        level,
        &dedup,
        &title,
        &body,
    )
    .await?;
    Ok(())
}

/// 「云端拿着的登录信息用不了」这条通知怎么措辞。
///
/// 刷步与站点是两种不同的东西：Zepp 是账号密码，没有「授权」可以重新给 —— 用户要做的
/// 是回去重新填一次密码；站点才需要重新授权一次会话。一律说「重新授权」，刷步用户会
/// 去找一个不存在的入口。
fn needs_auth(kind: &str, task: &str, detail: &str) -> (String, String) {
    let reason = match detail.trim() {
        "" => "云端拿着的登录信息不能用了",
        d => d,
    };
    if kind == "zepp-step" {
        (
            format!("云端刷步登录失败：{task}"),
            format!(
                "{reason}。请在这台电脑上重新保存一次 Zepp 密码（关掉再开一次这个任务的「由云端执行」也行），云端就会拿到新的账号。"
            ),
        )
    } else {
        (
            format!("需要重新授权：{task}"),
            format!(
                "{reason}。请打开桌面端，给这个站点重新授权，然后重新开启这个任务的「由云端执行」。"
            ),
        )
    }
}

/// 一句话后面补上原始原因。`detail` 由适配器给出、不含任何凭据；截断免得通知太长。
fn with_detail(base: &str, detail: &str) -> String {
    match detail.trim() {
        "" => format!("{base}。"),
        d => format!("{base}（{}）。", d.chars().take(200).collect::<String>()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 刷步登录被拒绝时不能说「站点凭据」「重新授权」：Zepp 是账号密码，用户要回去
    /// 重新填密码。原因也要原样带上，别用一句笼统的话盖住。
    #[test]
    fn a_zepp_login_failure_asks_for_the_password_not_for_authorization() {
        let (title, body) = needs_auth("zepp-step", "zepp-step", "Zepp 登录被拒绝：邮箱或密码错误");
        assert!(title.contains("刷步"), "{title}");
        assert!(!title.contains("重新授权"), "{title}");
        assert!(body.contains("邮箱或密码错误"), "{body}");
        assert!(body.contains("重新保存"), "{body}");
        assert!(!body.contains("站点"), "{body}");
    }

    /// 站点那条保持原样：它确实是一次会话失效，重新授权是对的。
    #[test]
    fn a_site_failure_keeps_the_reauthorize_wording() {
        let (title, body) = needs_auth("site-checkin", "site-checkin-1", "凭据未上传或已撤销");
        assert_eq!(title, "需要重新授权：site-checkin-1");
        assert!(body.contains("凭据未上传或已撤销"), "{body}");
        assert!(body.contains("站点"), "{body}");
    }

    /// 没有原因时也要是一句人话，不能出现空括号或没头没尾的句子。
    #[test]
    fn an_empty_detail_still_reads_like_a_sentence() {
        let (_, body) = needs_auth("zepp-step", "t", "   ");
        assert!(body.contains("登录信息不能用了"), "{body}");
        assert!(!body.contains("（）"), "{body}");

        assert_eq!(
            with_detail("云端没能完成这次执行", ""),
            "云端没能完成这次执行。"
        );
        assert_eq!(
            with_detail("云端没能完成这次执行", " HTTP 502 "),
            "云端没能完成这次执行（HTTP 502）。"
        );
    }
}
