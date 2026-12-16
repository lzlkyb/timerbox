use super::*;

/// 保存前规范化：账号去重、每个任务的时间表与参数范围、任务 id 唯一。
/// 校验失败返回面向用户的错误文案。
pub fn sanitize(cfg: &mut AppConfig) -> Result<(), String> {
    cfg.schema = SCHEMA_VERSION;
    cfg.sleep_gap_secs = cfg.sleep_gap_secs.min(MAX_GAP_SECS);

    // 窗口尺寸钳制。存了 0 或超小值时窗口会缩成一个点，而用户没有任何手段
    // 把它调回来（设置界面本身在窗口里）—— 这是必须挡在写盘之前的一道。
    cfg.window.width = cfg.window.width.clamp(MIN_WIN_W, MAX_WIN_W);
    cfg.window.height = cfg.window.height.clamp(MIN_WIN_H, MAX_WIN_H);

    let mut seen_users = HashSet::new();
    for a in &mut cfg.accounts {
        a.user = crate::zepp::auth::normalize_user(&a.user);
    }
    cfg.accounts.retain(|a| seen_users.insert(a.user.clone()));

    // 账号 ID 是任务绑定与云端凭据主体的引用键：空的补发，重复的后到者换新。
    let mut seen_account_ids = HashSet::new();
    for a in &mut cfg.accounts {
        a.id = a.id.trim().to_string();
        if a.id.is_empty() || !seen_account_ids.insert(a.id.clone()) {
            a.id = loop {
                let id = new_account_id();
                if seen_account_ids.insert(id.clone()) {
                    break id;
                }
            };
        }
    }

    // 同一个 id 只保留第一个：id 是 marker/日志的主键，重复会让两边互相覆盖
    let mut seen_ids = HashSet::new();
    cfg.tasks.retain(|t| seen_ids.insert(t.id.clone()));
    for t in &mut cfg.tasks {
        sanitize_task(t)?;
    }
    // 已经上云的任务必须还满足上云条件，否则这份配置一旦落盘就成了「云端在跑、本地不跑」
    check_cloud(cfg)?;

    // 站点授权同理：id 是任务与登记的引用键。没有 id 的条目无法被引用，直接丢弃。
    let mut seen_conns = HashSet::new();
    cfg.site_connections
        .retain(|c| !c.id.trim().is_empty() && seen_conns.insert(c.id.clone()));
    Ok(())
}

pub(super) fn sanitize_task(t: &mut TaskConfig) -> Result<(), String> {
    t.id = t.id.trim().to_string();
    if t.id.is_empty() {
        // 没有 id 就无法持久化状态，退回类型 id（同类任务只有一个时才安全）
        t.id = t.spec.kind_id().to_string();
    }
    t.name = t.name.trim().to_string();
    if t.name.is_empty() {
        t.name = t.spec.label().to_string();
    }

    // 越界星期直接剔除；全被剔光时退回"每天"，否则会永久不执行且看不出原因
    t.schedule.weekdays.retain(|d| *d <= 6);
    t.schedule.weekdays.sort_unstable();
    t.schedule.weekdays.dedup();
    if t.schedule.weekdays.is_empty() {
        t.schedule.weekdays = default_weekdays();
    }

    let before = t.schedule.times.len();
    t.schedule
        .times
        .retain(|s| crate::scheduler::parse_hhmm(s).is_some());
    if before > 0 && t.schedule.times.is_empty() {
        return Err(format!(
            "「{}」的执行时间格式不正确，请用 HH:MM，例如 08:30",
            t.name
        ));
    }
    t.schedule.times.sort();
    t.schedule.times.dedup();

    t.schedule.jitter_mins = t.schedule.jitter_mins.min(MAX_JITTER_MINS);

    match &mut t.spec {
        TaskSpec::ZeppStep {
            account_id,
            min_step,
            max_step,
            ..
        } => {
            *account_id = account_id.trim().to_string();
            if *min_step > *max_step {
                std::mem::swap(min_step, max_step);
            }
            *min_step = (*min_step).min(MAX_STEP_LIMIT);
            *max_step = (*max_step).min(MAX_STEP_LIMIT);
        }
        // 授权引用可以指向一个已不存在的连接（用户解绑后），此时任务显示「待授权」。
        // 这里只拦「根本没有引用」的脏数据。
        TaskSpec::SiteCheckin {
            template,
            connection,
        } => {
            *template = template.trim().to_string();
            *connection = connection.trim().to_string();
            if template.is_empty() || connection.is_empty() {
                return Err(format!("「{}」缺少签到模板或站点授权", t.name));
            }
        }
        TaskSpec::DailyCheckin { .. } => {}
        TaskSpec::ManualCheckin {
            site,
            confirmed_day,
        } => {
            *site = site.trim().to_ascii_lowercase();
            if crate::checkin::registry::candidate(site).is_none() {
                return Err(format!("「{}」的签到目标不在内置候选列表中", t.name));
            }
            if confirmed_day
                .as_deref()
                .is_some_and(|day| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_err())
            {
                *confirmed_day = None;
            }
        }
    }
    Ok(())
}

/// 保存前补回被清空的密码。
/// `get_config` 不再把密码发给前端，前端回传的 password 恒为空串；
/// 若直接落盘，任何一次保存（改步数、改时间）都会把密码抹掉。
pub fn merge_missing_passwords(target: &mut AppConfig, source: &AppConfig) {
    for a in &mut target.accounts {
        if a.password.is_empty() {
            let user = crate::zepp::auth::normalize_user(a.user.trim());
            if let Some(prev) = source
                .accounts
                .iter()
                .find(|x| x.user == user || x.user == a.user)
            {
                a.password.clone_from(&prev.password);
            }
        }
    }
}

/// 前端回传的账号如果没带 ID（旧前端或漏传），按账号名从旧配置里补回，
/// 不能让它被当成新账号重新发一个 ID —— 那样绑定的任务和云端凭据都会对不上。
pub fn merge_account_ids(target: &mut AppConfig, source: &AppConfig) {
    for a in &mut target.accounts {
        if a.id.trim().is_empty() {
            let user = crate::zepp::auth::normalize_user(a.user.trim());
            if let Some(prev) = source
                .accounts
                .iter()
                .find(|x| x.user == user || x.user == a.user)
            {
                a.id.clone_from(&prev.id);
            }
        }
    }
}

/// 拆分刷步任务时的显示名：原名后加脱敏账号，并保证不超过任务名的 100 字上限。
/// 多个账号时名称要区分归属，但不能因为加了后缀就写出超长名称。
pub fn zepp_split_name(base: &str, user: &str) -> String {
    let suffix = format!(" · {}", mask_user(user));
    let room = 100usize.saturating_sub(suffix.chars().count());
    let prefix: String = base.chars().take(room).collect();
    format!("{}{suffix}", prefix.trim_end())
}

/// 前端展示用：账号脱敏。按字符切，避免中文/emoji 落在字节边界外 panic。
///
/// 露出的部分有上限：两端各露「长度 ÷ 4」个字符（1 到 3 个），较长的尾部多留一位。
/// 以前固定露「前 3 后 4」，六七个字符的昵称等于原样显示 —— 而站点账号
/// 恰恰多半是这种短昵称。手机号是例外（一串数字本身就是用来认的），
/// 仍然露前 3 后 4；邮箱也还认得出来（`som***.com`）。
pub fn mask_user(user: &str) -> String {
    let chars: Vec<char> = user.chars().collect();
    let len = chars.len();
    if len <= 4 {
        return "***".into();
    }
    let keep = (len / 4).clamp(1, 3);
    let (head_n, tail_n) = if len >= 13 { (keep, 4) } else { (keep, keep) };
    let (head_n, tail_n) = if len >= 11 && chars.iter().all(|c| c.is_ascii_digit()) {
        (3, 4)
    } else {
        (head_n, tail_n)
    };
    let head: String = chars[..head_n].iter().collect();
    let rest: String = chars[len - tail_n..].iter().collect();
    format!("{head}***{rest}")
}
