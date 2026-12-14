//! 站点签到：模板、结果、提交登记、浏览器执行器与站点适配器。
//!
//! 与刷步的关系是并列而不是替代：`TaskSpec` 多一个变体，调度、日志、通知这些
//! 骨架照旧复用，只有「怎么执行」和「结果怎么解读」在这里实现。
//!
//! 凭据边界：站点账号、会话只在 `browser`（隔离配置目录）与 `bind`/`adapter`
//! （执行）之间流转；`config`、`ledger`、`run_log` 里只有引用和脱敏标签。
//!
//! 两个动作类型对应两种站点：
//!
//! | 类型 | 动作 | 成功证据 |
//! | --- | --- | --- |
//! | [`Action::Relogin`] | 退出站点会话后重新登录（登录即签到） | 登录回调接口的响应 |
//! | [`Action::Click`] | 独立的签到按钮 | 按钮对应接口的响应 + 状态回查 |

#[path = "签到验收.rs"]
pub mod acceptance;
pub mod adapter;
pub mod bind;
pub mod browser;
pub mod execute;
pub mod health;
pub mod ledger;
pub mod net;
pub mod probe;
pub mod registry;
pub mod result;
pub mod template;
pub mod unsupported;

#[cfg(test)]
mod e2e;

#[cfg(test)]
pub(crate) mod mock_site;

#[cfg(test)]
pub(crate) mod test_registry;

pub use result::{CheckinOutcome, CheckinResult};
