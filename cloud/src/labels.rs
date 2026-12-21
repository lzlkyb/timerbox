//! 展示层文案映射：数据库和接口里继续存编码值（协议不变），只在给人看的地方翻译。
//!
//! 所有映射集中在这里，未知值原样返回，避免新枚举上线后在页面上露出英文。

/// 运行结论（runs.outcome）。
pub fn outcome_label(value: &str) -> String {
    match value {
        "checked-in" => "签到成功".into(),
        "already-checked-in" => "今天已签到".into(),
        "success" => "成功".into(),
        "checked" => "成功".into(),
        "failed" => "失败".into(),
        "needs-auth" => "需重新授权".into(),
        "uncertain" | "needs-verification" => "结果待核实".into(),
        "unconfirmed" => "待确认".into(),
        "skipped" => "已跳过".into(),
        "retryable" => "待重试".into(),
        "deferred" => "已延后".into(),
        "refused" => "站点拒绝".into(),
        "site-rejected" => "站点异常".into(),
        "quota-full" => "配额已用完".into(),
        other => other.into(),
    }
}

/// 触发方式（runs.trigger / cloud_jobs.trigger）。
pub fn trigger_label(value: &str) -> String {
    match value {
        "schedule" => "定时".into(),
        "web" => "网页手动".into(),
        "manual" => "手动".into(),
        "retry" => "重试".into(),
        "handoff" => "本机交接".into(),
        other => other.into(),
    }
}

/// 任务类型（tasks.kind / cloud_jobs.kind）。
pub fn kind_label(value: &str) -> String {
    if let Some(site) = crate::daily::Site::from_kind(value) {
        return format!("{} 签到", site.label());
    }
    match value {
        "zepp-step" => "刷步".into(),
        "site-checkin" => "站点签到".into(),
        "daily-checkin" => "后台自动签到".into(),
        "manual-checkin" => "人工签到提醒".into(),
        other => other.into(),
    }
}

/// 云端作业状态（cloud_jobs.status）。
pub fn job_status_label(value: &str) -> String {
    match value {
        "queued" => "排队中".into(),
        "running" => "执行中".into(),
        "done" => "已完成".into(),
        "failed" => "失败".into(),
        "needs_auth" => "需重新授权".into(),
        "uncertain" => "结果待核实".into(),
        other => other.into(),
    }
}

/// 设备命令状态（commands.status）。
pub fn command_status_label(value: &str) -> String {
    match value {
        "pending" => "排队中".into(),
        "delivered" => "已送达".into(),
        "done" => "已完成".into(),
        "failed" => "失败".into(),
        "expired" => "已过期".into(),
        other => other.into(),
    }
}

/// 凭据类型（credentials.kind）与通知渠道类型。
pub fn credential_label(value: &str) -> String {
    if let Some(site) = crate::daily::Site::from_credential(value) {
        return format!("{} 凭据", site.label());
    }
    match value {
        "zepp-account" => "Zepp 账号".into(),
        "newapi-token" => "New API 令牌".into(),
        "webhook" => "Webhook".into(),
        "smtp" => "邮件".into(),
        other => other.into(),
    }
}

/// 通知级别（notifications.level）。
pub fn level_label(value: &str) -> String {
    match value {
        "info" => "提示".into(),
        "alert" => "告警".into(),
        other => other.into(),
    }
}

/// 通知投递状态（notifications.status）。
pub fn notify_status_label(value: &str) -> String {
    match value {
        "queued" => "排队中".into(),
        "sent" => "已送达".into(),
        "failed" => "失败".into(),
        other => other.into(),
    }
}

/// 租户状态（tenants.status）。
pub fn tenant_status_label(value: &str) -> String {
    match value {
        "active" => "正常".into(),
        "disabled" => "已封禁".into(),
        other => other.into(),
    }
}

/// 注册来源（由管理员列表/报表 SQL 派生，不落库）：open 开放注册、invite 邀请注册、admin 管理员创建。
pub fn register_source_label(value: &str) -> String {
    match value {
        "open" => "开放注册".into(),
        "invite" => "邀请注册".into(),
        "admin" => "管理员创建".into(),
        other => other.into(),
    }
}

/// 站点配额状态（site_limits.status）。
pub fn site_status_label(value: &str) -> String {
    match value {
        "open" => "正常".into(),
        "paused" => "已暂停".into(),
        other => other.into(),
    }
}

/// 后台循环名（workers.snapshot().name）。
pub fn worker_label(value: &str) -> String {
    match value {
        "scheduler" => "任务调度".into(),
        "notify" => "通知投递".into(),
        "retention" => "数据清理".into(),
        "billing" => "会员查账".into(),
        other => other.into(),
    }
}

/// 审计动作编码。
pub fn action_label(value: &str) -> String {
    match value {
        "account.export" => "导出账号数据".into(),
        "billing.order.create" => "创建会员订单".into(),
        "billing.order.failed" => "创建会员订单失败".into(),
        "billing.order.cancel" => "关闭会员订单".into(),
        "billing.refund" => "登记退款".into(),
        "billing.daily_close" => "日终对账异常".into(),
        "billing.appeal.submit" => "提交申诉".into(),
        "billing.appeal.approve" => "申诉通过".into(),
        "billing.appeal.reject" => "申诉驳回".into(),
        "billing.appeal.settle" => "申诉补单".into(),
        "billing.unmatched.link" => "关联待认领流水".into(),
        "billing.unmatched.reopen" => "补开已支付订单".into(),
        "billing.unmatched.ignore" => "忽略待认领流水".into(),
        "billing.claim.settle" => "误付认领直接结算".into(),
        "billing.claim.partial" => "误付认领部分付款".into(),
        "billing.claim.topup_refresh" => "刷新补差金额".into(),
        "billing.claim.close" => "关闭部分付款订单".into(),
        "billing.claim.manual_settle" => "人工补齐部分付款".into(),
        "billing.claim.revoke" => "撤销认领".into(),
        "billing.claim.partial_timeout" => "部分付款超时关闭".into(),
        "billing.claim.duplicate_renew" => "重复付款转续费".into(),
        "billing.claim.duplicate_refund" => "重复付款申请退款".into(),
        "billing.refund.complete" => "完成退款任务".into(),
        "billing.task.done" => "完成运营任务".into(),
        "membership.code.redeem" => "兑换会员码".into(),
        "membership.codes.create" => "生成兑换码".into(),
        "membership.codes.disable" => "停用兑换码".into(),
        "membership.grants.batch" => "批量发放会员".into(),
        "membership.gift.launch" => "首发赠送".into(),
        "membership.gift.register" => "注册赠送".into(),
        "membership.referral.code" => "生成推荐码".into(),
        "membership.referral.bind" => "绑定推荐关系".into(),
        "membership.referral.reward" => "发放推荐奖励".into(),
        "membership.referral.limit" => "推荐奖励月上限".into(),
        "membership.referral.block" => "推荐达成风控拦截".into(),
        "membership.referral.rule" => "修改推荐规则".into(),
        "membership.referral.revoke" => "撤销推荐奖励".into(),
        "membership.referral.flag" => "限制推荐参与".into(),
        "membership.referral.unflag" => "解除推荐限制".into(),
        "membership.referral.appeal" => "提交推荐申诉".into(),
        "membership.settings" => "修改会员开关".into(),
        "membership.downgrade" => "到期降级暂停任务".into(),
        "membership.downgrade.keep" => "选择保留任务".into(),
        "membership.downgrade.resume" => "恢复暂停任务".into(),
        "membership.migrate_legacy" => "迁移历史套餐".into(),
        "service.incident.create" => "创建故障事件".into(),
        "service.incident.update" => "更新故障事件".into(),
        "service.incident.close" => "关闭故障事件".into(),
        "service.incident.batch.create" => "创建补偿批次".into(),
        "service.incident.batch.run" => "发放故障补偿".into(),
        "service.incident.compensate" => "单用户故障补偿".into(),
        "admin.password.change" => "管理员修改自己的密码".into(),
        "admin.password.reset" => "管理员重置密码".into(),
        "admin.recovery.generate" => "生成管理员恢复码".into(),
        "channel.upsert" => "保存通知渠道".into(),
        "credential.read" => "读取凭据".into(),
        "credential.revoke" => "撤销凭据".into(),
        "credential.upsert" => "上传凭据".into(),
        "device.revoke" => "吊销设备".into(),
        "keys.rotate" => "轮换密钥".into(),
        "keys.rotate.failed" => "轮换密钥中止".into(),
        "registration.mode" => "修改注册方式".into(),
        "site.limit" => "修改站点配额".into(),
        "tenant.delete" => "注销账号".into(),
        "tenant.password.reset" => "重置账号密码".into(),
        "tenant.password.set" => "设置账号密码".into(),
        "tenant.join" => "接受邀请注册".into(),
        "tenant.register" => "注册账号".into(),
        "tenant.status" => "修改账号状态".into(),
        other => other.into(),
    }
}

/// 旧审计详情里的英文枚举翻译成中文；新写入的详情本身已经是中文。
/// 只替换整词或固定后缀，不碰邮箱、域名和自由文本。
pub fn audit_detail(detail: &str) -> String {
    let mut text = detail.replace("（free 套餐）", "（免费套餐）");
    for (from, to) in [
        (" → active", " → 正常"),
        (" → disabled", " → 已封禁"),
        (" → open", " → 开放注册"),
        (" → closed", " → 关闭注册"),
        (" → invite", " → 邀请制"),
        ("，open", "，正常"),
        ("，paused", "，已暂停"),
    ] {
        text = text.replace(from, to);
    }
    // 旧记录的首个词是凭据/渠道类型编码（如 `zepp-account default 177***.com`）。
    let head_len = text.find(' ').unwrap_or(text.len());
    let (head, rest) = text.split_at(head_len);
    let mapped = credential_label(head);
    if mapped != head {
        format!("{mapped}{rest}")
    } else {
        text
    }
}

/// 通知投递失败原因的中文摘要。未识别的错误返回截断后的原文，原文仍由页面折叠展示。
pub fn notify_error_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("没有启用的通知渠道") {
        return trimmed.to_string();
    }
    let lower = trimmed.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    let summary = if has(&["timed out", "timeout", "超时"]) {
        "连接超时，对方服务未在限定时间内响应"
    } else if has(&[
        "dns",
        "failed to lookup",
        "name or service not known",
        "no such host",
    ]) {
        "域名解析失败，请检查服务器地址"
    } else if has(&["connection refused", "actively refused"]) {
        "连接被拒绝，对方端口未开放或服务未启动"
    } else if has(&["certificate", "tls", "ssl", "handshake"]) {
        "TLS 证书或握手失败"
    } else if has(&[
        "535",
        "authentication failed",
        "auth failed",
        "unauthorized",
        "401",
    ]) {
        "认证失败，请检查账号、密码或授权码"
    } else if has(&["403", "forbidden"]) {
        "对方拒绝访问（403）"
    } else if has(&["429", "too many requests"]) {
        "请求过于频繁，被对方限流（429）"
    } else if has(&["502", "503", "504"]) {
        "对方服务暂时不可用（5xx）"
    } else if has(&[
        "connection",
        "connect",
        "network",
        "unreachable",
        "reset by peer",
    ]) {
        "网络连接失败，请检查网络或代理设置"
    } else if lower.contains("smtp") {
        "SMTP 投递失败"
    } else {
        return truncate_chars(trimmed, 120);
    };
    summary.to_string()
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    format!("{}…", text.chars().take(max).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codes_map_to_chinese_and_unknown_passthrough() {
        assert_eq!(outcome_label("checked-in"), "签到成功");
        assert_eq!(outcome_label("already-checked-in"), "今天已签到");
        assert_eq!(outcome_label("brand-new"), "brand-new");
        assert_eq!(trigger_label("schedule"), "定时");
        assert_eq!(trigger_label("web"), "网页手动");
        assert_eq!(job_status_label("needs_auth"), "需重新授权");
        assert_eq!(level_label("alert"), "告警");
        assert_eq!(tenant_status_label("disabled"), "已封禁");
        assert_eq!(register_source_label("open"), "开放注册");
        assert_eq!(register_source_label("invite"), "邀请注册");
        assert_eq!(register_source_label("admin"), "管理员创建");
        assert_eq!(register_source_label("weird"), "weird");
        assert_eq!(action_label("tenant.join"), "接受邀请注册");
        assert_eq!(site_status_label("paused"), "已暂停");
        assert_eq!(worker_label("scheduler"), "任务调度");
        assert_eq!(action_label("credential.upsert"), "上传凭据");
        assert_eq!(action_label("unknown.action"), "unknown.action");
        assert_eq!(kind_label("zepp-step"), "刷步");
        assert_eq!(kind_label("workbuddy-checkin"), "WorkBuddy 签到");
        assert_eq!(credential_label("zepp-account"), "Zepp 账号");
        assert_eq!(credential_label("workbuddy-access"), "WorkBuddy 凭据");
        assert_eq!(command_status_label("delivered"), "已送达");
    }

    #[test]
    fn legacy_audit_detail_translates_enums_only() {
        assert_eq!(audit_detail("租户 5 → disabled"), "租户 5 → 已封禁");
        assert_eq!(audit_detail("租户 5 → active"), "租户 5 → 正常");
        assert_eq!(audit_detail("注册方式 → open"), "注册方式 → 开放注册");
        assert_eq!(
            audit_detail("api.example.com 每日上限 200，paused"),
            "api.example.com 每日上限 200，已暂停"
        );
        assert_eq!(
            audit_detail("zepp-account default 177***.com"),
            "Zepp 账号 default 177***.com"
        );
        assert_eq!(
            audit_detail("邮箱验证后自助注册（free 套餐）"),
            "邮箱验证后自助注册（免费套餐）"
        );
        // 不含枚举的文本保持原样
        assert_eq!(
            audit_detail("设备 1「办公室电脑」，连带撤销凭据 2 条"),
            "设备 1「办公室电脑」，连带撤销凭据 2 条"
        );
    }

    #[test]
    fn notify_error_summary_covers_common_failures() {
        assert_eq!(
            notify_error_summary("error sending request: timed out"),
            "连接超时，对方服务未在限定时间内响应"
        );
        assert_eq!(
            notify_error_summary("dns error: failed to lookup address information"),
            "域名解析失败，请检查服务器地址"
        );
        assert_eq!(
            notify_error_summary("SMTP 投递失败：authentication failed"),
            "认证失败，请检查账号、密码或授权码"
        );
        assert_eq!(
            notify_error_summary("没有启用的通知渠道"),
            "没有启用的通知渠道"
        );
        // 未识别的错误保留原文（超长截断）
        let raw = "x".repeat(200);
        assert!(notify_error_summary(&raw).ends_with('…'));
        assert_eq!(notify_error_summary(""), "");
    }
}
