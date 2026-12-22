//! 前端 ↔ 后端的 Tauri IPC 命令层。**本文件只做聚合，不含实现。**
//!
//! 拆分原则：每个关注点一个子模块，新增命令三处改动——
//! 1. 在对应子模块写 `#[tauri::command]`；
//! 2. 本文件 `mod` + `pub use`；
//! 3. `lib.rs` 的 `invoke_handler!` 加一行。
//!
//! 为什么不是一个大文件：加签到任务时 `commands.rs` 会涨到 700 行以上，
//! 「改配置」和「刷步执行」混在一起，改一处要先读完全文才敢动手。

mod account_cmds;
mod agent_cmds;
mod checkin_cmds;
mod cloud_admin;
mod cloud_cmds;
mod cloud_membership;
mod cloud_membership_admin;
mod config_cmds;
mod exec;
mod run_cmds;
mod status_cmds;
mod system_cmds;
mod task_cmds;
mod zepp_cmds;

pub use account_cmds::*;
pub use agent_cmds::*;
pub use checkin_cmds::*;
pub use cloud_admin::*;
pub use cloud_cmds::*;
pub use cloud_membership::*;
pub use cloud_membership_admin::*;
pub use config_cmds::*;
pub use exec::*;
pub use run_cmds::*;
pub use status_cmds::*;
pub use system_cmds::*;
pub use task_cmds::*;
pub use zepp_cmds::*;

// AI 管家复用的只读内核与校验：和界面走同一份逻辑，不在别处再抄一遍。
pub(crate) use checkin_cmds::add_checkin_task_with_schedule_core as add_checkin_task_agent_core;
pub(crate) use cloud_cmds::cloud_view;
pub(crate) use config_cmds::save_config_core;
pub(crate) use status_cmds::status_snapshot;
pub(crate) use task_cmds::{resolve_accounts, validate_schedule, validate_task_name};
