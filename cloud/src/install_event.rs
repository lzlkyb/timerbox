//! 两端共享的计数组。每批独立编号，不含任何跨批次标识。
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Login {
    Guest,
    Unknown,
    Signed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct First {
    pub platform: String,
    pub version: String,
    pub week: bool,
    pub month: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallEvent {
    pub batch: String,
    pub day: String,
    pub first: Option<First>,
    pub previous: Option<Login>,
    pub login: Login,
    pub automatic: bool,
}
