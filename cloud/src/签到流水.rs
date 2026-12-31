//! 两端共用的 AgentRouter 对账。只记录金额，不保存原始流水。
use super::{Api, Site, State, today};
use crate::readings::{Balance, BalanceReading};
use serde_json::Value;

pub const PATH: &str = "/api/log/self?type=4&p=1&page_size=100";
pub const PENDING: &str = "暂未核实今日签到奖励，请在 AgentRouter 核对到账流水";
pub const CONFIRMED: &str = "已核实当前账号今日签到流水";

pub const AUTH: &str = "请检查 AgentRouter 授权或完成站点验证";
pub const RECEIVED: &str = "已登录并核实今日新增签到流水";

pub fn valid_password(password: &str) -> bool {
    !password.is_empty() && password.len() <= 512 && !password.chars().any(char::is_control)
}

pub fn parts(value: &str) -> Option<(&str, &str)> {
    let (uid, token) = value.split_once(':')?;
    (uid.parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == uid)
        && super::valid(value)
        && !token.is_empty()
        && !token.starts_with("sk-")
        && !token.contains(':'))
    .then_some((uid, token))
}

// 以百万分之一美元累加，避免逐笔浮点相加影响金额显示。
fn micros(text: &str) -> Option<u64> {
    let text = text
        .trim()
        .strip_prefix("每日签到成功")?
        .strip_prefix(['，', ','])?
        .trim_start()
        .strip_prefix("增加额度")?
        .trim_start()
        .strip_prefix(['$', '＄'])?
        .strip_suffix("额度")?
        .trim();
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || whole.len() > 9
        || fraction.len() > 6
        || text.ends_with('.')
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let value =
        whole.parse::<u64>().ok()? * 1_000_000 + format!("{fraction:0<6}").parse::<u64>().ok()?;
    (value > 0).then_some(value)
}

#[derive(Debug, PartialEq)]
pub enum Evidence {
    Paid { at: i64, usd: f64 },
    Missing,
    Unknown,
}
fn same(id: &Value, uid: &str) -> bool {
    id.as_str() == Some(uid) || id.as_u64().is_some_and(|n| n.to_string() == uid)
}

pub fn evidence(body: &Value, uid: &str, now: i64, balance: &mut BalanceReading) -> Evidence {
    use chrono::Datelike;
    balance.today_usd = None;
    balance.month_usd = None;
    balance.ledger_usd = None;
    let data = &body["data"];
    let Some(rows) = data["items"].as_array().or_else(|| data.as_array()) else {
        return Evidence::Unknown;
    };
    if body["success"] != true || rows.len() > 100 || uid.is_empty() {
        return Evidence::Unknown;
    }
    let day = |t: i64| (t + 8 * 3600).div_euclid(86400);
    let Some(local) = chrono::DateTime::from_timestamp(now + 8 * 3600, 0) else {
        return Evidence::Unknown;
    };
    let first = day(now) - i64::from(local.day0());
    let mut days = std::collections::HashSet::new();
    let (mut month, mut total) = (0u64, 0u64);
    let mut valid = true;
    let mut descending = true;
    let mut previous = now;
    let mut result = Evidence::Missing;
    for row in rows {
        if !same(&row["user_id"], uid) {
            return Evidence::Unknown;
        }
        let Some(at) = row["created_at"].as_i64().filter(|t| *t > 0 && *t <= now) else {
            return Evidence::Unknown;
        };
        descending &= at <= previous;
        previous = at;
        if row["type"] != 4 {
            valid = false;
            continue;
        }
        let Some(text) = row["content"].as_str() else {
            valid = false;
            continue;
        };
        if !text.trim().starts_with("每日签到成功") {
            continue;
        }
        let Some(value) = micros(text).filter(|_| days.insert(day(at))) else {
            if day(at) == day(now) {
                return Evidence::Unknown;
            }
            valid = false;
            continue;
        };
        total += value;
        if day(at) >= first {
            month += value;
        }
        if day(at) == day(now) {
            result = Evidence::Paid {
                at,
                usd: value as f64 / 1e6,
            };
        }
    }
    if let Evidence::Paid { usd, .. } = result {
        balance.today_usd = serde_json::Number::from_f64(usd);
    }
    // 仅在覆盖整个统计区间时汇总。站点可能只保留部分历史，不能称为终身收益。
    let complete = data["total"].as_u64() == Some(rows.len() as u64);
    if valid && !days.is_empty() {
        if complete || (descending && day(previous) < first) {
            balance.month_usd = serde_json::Number::from_f64(month as f64 / 1e6);
        }
        if complete {
            balance.ledger_usd = serde_json::Number::from_f64(total as f64 / 1e6);
        }
    }
    // 第一页未覆盖全天时，不能由缺少一条记录推断尚未发放。
    // 记录按时间倒序返回且本页最旧一条已早于今天时，今天的记录若存在必然在本页，
    // 可以确认今天尚未发放；否则只有覆盖全部记录（complete）才能下结论。
    let truncated = rows.len() == 100
        || data["total"]
            .as_u64()
            .is_some_and(|n| n > rows.len() as u64);
    let covers_today = complete || (descending && day(previous) < day(now));
    if result == Evidence::Missing && truncated && !covers_today {
        return Evidence::Unknown;
    }
    result
}

impl Api {
    async fn read_agent(&self, path: &str) -> Result<Value, State> {
        if !self.site.is_agent() {
            return Err(State::Unknown);
        }
        let (uid, token) = parts(&self.token).ok_or(State::Auth)?;
        let get = |client: &reqwest::Client, path: &str| {
            client
                .get(format!("{}{path}", self.origin))
                .bearer_auth(token)
                .header("New-Api-User", uid)
                .header("Cache-Control", "no-store")
        };
        let mut response = match get(&self.client, path).send().await {
            Err(e) if e.is_connect() => match &self.fallback {
                Some(client) => get(client, path).send().await,
                None => return Err(State::Retry),
            },
            other => other,
        }
        .map_err(|_| State::Retry)?;
        // 部分版本的流水路径带尾斜线。只尝试固定的同站路径，不跟随外部跳转。
        if path == PATH && matches!(response.status().as_u16(), 301 | 307 | 308 | 404) {
            response = get(&self.client, "/api/log/self/?type=4&p=1&page_size=100")
                .send()
                .await
                .map_err(|_| State::Retry)?;
        }
        match response.status().as_u16() {
            401 | 403 => Err(State::Auth),
            429 | 500..=599 => Err(State::Retry),
            200 => response.json().await.map_err(|_| State::Unknown),
            _ => Err(State::Unknown),
        }
    }

    pub async fn audit(&self, day: &str, balance: &mut BalanceReading) -> Result<bool, State> {
        self.inspect_agent(day, balance)
            .await
            .map(|(paid, _)| paid.is_some())
    }

    pub(super) async fn agent_profile(&self, balance: &mut BalanceReading) -> Result<Value, State> {
        let (uid, _) = parts(&self.token).ok_or(State::Auth)?;
        let profile = self.read_agent("/api/user/self").await?;
        if profile["success"] != true || !same(&profile["data"]["id"], uid) {
            return Err(State::Auth);
        }
        balance.record_after(profile["data"]["quota"].as_u64().map(|quota| Balance {
            quota,
            per_unit: 500_000,
        }));
        balance.used_quota = profile["data"]["used_quota"].as_u64();
        Ok(profile)
    }

    // 登录名仅从已核验的本人资料取得，避免用甲的令牌查询、用乙的账号登录。
    pub async fn inspect_agent(
        &self,
        day: &str,
        balance: &mut BalanceReading,
    ) -> Result<(Option<i64>, String), State> {
        if today() != day {
            return Err(State::Unknown);
        }
        let (uid, _) = parts(&self.token).ok_or(State::Auth)?;
        let profile = self.agent_profile(balance).await?;
        let login = ["email", "username"]
            .into_iter()
            .filter_map(|key| profile["data"][key].as_str())
            .find(|v| !v.trim().is_empty())
            .unwrap_or_default();
        if self.site == Site::AgentrouterClaim && login.is_empty() {
            return Err(State::Auth);
        }
        let logs = self.read_agent(PATH).await?;
        if today() != day {
            return Err(State::Unknown);
        }
        if self.site == Site::AgentrouterClaim {
            let data = &logs["data"];
            if let Some(rows) = data["items"].as_array().or_else(|| data.as_array()) {
                if rows.iter().any(|row| !same(&row["user_id"], uid)) {
                    return Err(State::Auth);
                }
                if rows
                    .iter()
                    .any(|row| row["type"] != 4 || !row["content"].is_string())
                {
                    return Err(State::Unknown);
                }
            }
        }
        match evidence(&logs, uid, chrono::Utc::now().timestamp(), balance) {
            Evidence::Paid { at, .. } => Ok((Some(at), login.to_owned())),
            Evidence::Missing => Ok((None, login.to_owned())),
            Evidence::Unknown => Err(State::Unknown),
        }
    }

    // 登记后只提交一次。登录响应和 Cookie 不落盘，流水仍由绑定的个人令牌读取。
    pub async fn claim_agent(
        &self,
        day: &str,
        login: &str,
        password: &str,
        balance: &mut BalanceReading,
    ) -> Result<bool, State> {
        if self.site != Site::AgentrouterClaim
            || day != today()
            || login.is_empty()
            || !valid_password(password)
        {
            return Err(State::Unknown);
        }
        let (uid, _) = parts(&self.token).ok_or(State::Auth)?;
        let start = chrono::Utc::now().timestamp();
        let response = self
            .client
            .post(format!("{}/api/user/login", self.origin))
            .json(&serde_json::json!({"username":login,"password":password}))
            .send()
            .await;
        let mut confirmed = false;
        if let Ok(res) = response {
            match res.status().as_u16() {
                400 | 401 | 403 => return Err(State::Auth),
                200 => {
                    if let Ok(body) = res.json::<Value>().await {
                        let data = &body["data"];
                        if body["success"] == false
                            || data["require_2fa"] == true
                            || (data.get("id").is_some() && !same(&data["id"], uid))
                        {
                            return Err(State::Auth);
                        }
                        confirmed = body["success"] == true
                            && same(&data["id"], uid)
                            && data["checked_in"] == true;
                    }
                }
                _ => {}
            }
        }
        balance.before = balance.after.take();
        balance.before_at = balance.after_at.take();
        let (paid, _) = self.inspect_agent(day, balance).await?;
        match paid {
            Some(at) => Ok(confirmed && at >= start),
            None => Err(State::Unknown),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn totals_are_scoped_to_beijing_month_and_complete_ledger() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-03-02T00:00:00+08:00")
            .unwrap()
            .timestamp();
        let row = |at: i64, amount: &str| {
            json!({"user_id":42,"type":4,"created_at":at,
            "content":format!("每日签到成功，增加额度 ${amount} 额度")})
        };
        let mut body = json!({"success":true,"data":{"total":3,"items":[
            row(now,"0.1"), row(now-86400,"0.2"),row(now-86401,"25.55")
        ]}});
        let mut b = BalanceReading::default();
        for _ in 0..2 {
            assert!(matches!(
                evidence(&body, "42", now, &mut b),
                Evidence::Paid { .. }
            ));
            assert_eq!(b.month_usd, serde_json::Number::from_f64(0.3));
            assert_eq!(b.ledger_usd, serde_json::Number::from_f64(25.85));
        }
        body["data"]["total"] = json!(15);
        evidence(&body, "42", now, &mut b);
        assert!(b.ledger_usd.is_none());
        body["data"]["items"][2] = row(now - 86400, "12");
        evidence(&body, "42", now, &mut b);
        assert!(b.month_usd.is_none() && b.ledger_usd.is_none());
        body["data"]["items"][2]["user_id"] = json!(43);
        assert_eq!(evidence(&body, "42", now, &mut b), Evidence::Unknown);
        assert!(b.today_usd.is_none() && b.month_usd.is_none() && b.ledger_usd.is_none());
    }
    #[test]
    fn full_first_page_ordered_newest_first_proves_today_missing() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-03-02T09:00:00+08:00")
            .unwrap()
            .timestamp();
        let row = |days_ago: i64| {
            json!({
                "user_id": 42,
                "type": 4,
                "created_at": now - days_ago * 86400,
                "content": "每日签到成功，增加额度 $25 额度"
            })
        };
        // 第一页满 100 条且还有更多记录；最新一条是昨天，说明今天的记录确实不在站点里。
        let mut body = json!({"success": true, "data": {
            "total": 150,
            "items": (1..=100).map(row).collect::<Vec<_>>()
        }});
        let mut b = BalanceReading::default();
        assert_eq!(evidence(&body, "42", now, &mut b), Evidence::Missing);
        assert!(b.month_usd.is_some());
        assert!(b.ledger_usd.is_none());
        // 满页且最旧一条仍是今天：不能排除今天的记录在后面的页里。
        let today: Vec<Value> = (0..100)
            .map(|_| {
                json!({
                    "user_id": 42,
                    "type": 4,
                    "created_at": now - 60,
                    "content": "邀请奖励 $5 额度"
                })
            })
            .collect();
        body["data"]["items"] = json!(today);
        assert_eq!(evidence(&body, "42", now, &mut b), Evidence::Unknown);
        // 总数恰好 100 条（没有截断）时可以直接确认今天未发放。
        body["data"]["total"] = json!(100);
        body["data"]["items"] = json!((1..=100).map(row).collect::<Vec<_>>());
        assert_eq!(evidence(&body, "42", now, &mut b), Evidence::Missing);
    }
    #[test]
    fn rewards_are_scoped_to_owner_and_beijing_day() {
        let now = 86400 * 20000 - 8 * 3600;
        let mut row = json!({"user_id":42,"type":4,"created_at":now,"content":"每日签到成功，增加额度 $25.50 额度"});
        let read = |row: &Value| {
            evidence(
                &json!({"success":true,"data":{"items":[row]}}),
                "42",
                now,
                &mut BalanceReading::default(),
            )
        };
        assert_eq!(read(&row), Evidence::Paid { at: now, usd: 25.5 });
        row["created_at"] = json!(now - 1);
        assert_eq!(read(&row), Evidence::Missing);
        row["created_at"] = json!(now);
        row["user_id"] = json!(43);
        assert_eq!(read(&row), Evidence::Unknown);
        row["user_id"] = json!(42);
        for text in [
            "邀请奖励 $25 额度",
            "每日签到成功，增加额度 $NaN 额度",
            "每日签到成功，增加额度 $12 额度 撤回",
        ] {
            row["content"] = json!(text);
            assert!(!matches!(read(&row), Evidence::Paid { .. }));
        }
        assert!(parts("42:sk-invalid").is_none());
    }
}
