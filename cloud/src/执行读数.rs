//! 两端共享的运行读数，只保留数值字段，不保存上游响应。
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

pub fn sample_time() -> String {
    (chrono::Utc::now() + chrono::Duration::hours(8))
        .format("%F %T")
        .to_string()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepReading {
    pub business_day: String,
    pub before: Option<u64>,
    pub before_at: Option<String>,
    pub before_error: bool,
    pub after_at: Option<String>,
}

impl StepReading {
    pub fn capture<E>(&mut self, read: Result<Option<u64>, E>, at: String) {
        self.before_error = read.is_err();
        self.before = read.ok().flatten();
        self.before_at = Some(at);
    }
}

/// 站点额度：用户对象里的余额，连同站点的换算比例。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Balance {
    /// 余额，站点自己的额度单位
    pub quota: u64,
    /// 多少额度单位等于 1 美元
    pub per_unit: u64,
}

impl Balance {
    /// 折成美元。换算比例为 0 时折不了。
    pub fn dollars(&self) -> Option<f64> {
        (self.per_unit > 0).then(|| self.quota as f64 / self.per_unit as f64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    #[serde(rename = "积分")]
    Credit,
    #[serde(rename = "额度")]
    Quota,
    /// 魔搭 ModelScope 的魔粒。与积分分开显示，避免把站点奖励说成平台积分。
    #[serde(rename = "魔粒")]
    Magicube,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reward {
    pub amount: Number,
    pub unit: Unit,
}

impl Reward {
    pub fn from_value(value: &Value, unit: Unit) -> Option<Self> {
        let amount = value.as_number()?.clone();
        (amount.as_f64()? >= 0.0).then_some(Self { amount, unit })
    }
    pub fn newapi(data: &Value, field: &str) -> Option<Self> {
        // 自定义模板的数字可能是状态码或签到天数。
        if field != "quota_awarded" {
            return None;
        }
        Self::from_value(&data[field], Unit::Quota)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BalanceReading {
    pub before: Option<Balance>,
    pub before_at: Option<String>,
    pub after: Option<Balance>,
    pub after_at: Option<String>,
    /// 星驰原生小数额度不能套用 New API 的整数美元换算。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_quota: Option<f64>,
    /// 魔搭可用魔粒，不含预扣额度。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_magicubes: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_quota: Option<u64>,
    pub reward: Option<Reward>,
    pub delayed: bool,
    /// 当日流水金额可重复查询，不能计为本次新增。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today_usd: Option<Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub month_usd: Option<Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ledger_usd: Option<Number>,
    /// WorkBuddy 积分余额（旧客户端/旧云端没有该字段，缺省即未读取）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<CreditsReading>,
}

/// WorkBuddy 积分余额（按账号读取的只读快照）。与 `Balance` 分开是因为积分不是
/// 「额度 ÷ 每美元额度」，不参与美元折算，单位固定是「积分」。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreditsReading {
    /// 剩余积分（优先取服务端 `TotalCredits`；没有时按积分分组 / 积分包的
    /// `CycleRemainCapacity` 求和，或企业用量剩余）
    pub remaining: f64,
    /// 读取时间（北京时间，与 `sample_time` 同格式）
    pub at: String,
}

impl BalanceReading {
    pub fn record_before(&mut self, value: Option<Balance>) {
        self.before = value;
        self.before_at = value.map(|_| sample_time());
    }
    pub fn record_after(&mut self, value: Option<Balance>) {
        self.after = value;
        self.after_at = value.map(|_| sample_time());
    }
}

impl CreditsReading {
    pub fn at_now(remaining: f64) -> Self {
        Self {
            remaining,
            at: sample_time(),
        }
    }
}
