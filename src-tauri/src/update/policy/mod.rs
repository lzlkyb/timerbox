//! 强制更新策略（最低可用版本）。
//!
//! ## 为什么单独一份文件，不塞进 updater.json
//!
//! `updater.json` 由 `tauri-plugin-updater` 解析，往里加自定义字段等于拿别人的
//! schema 赌未来。策略独立还有个运维收益：改「是否强制」不需要重新构建发版。
//!
//! ## 判定原则：fail-open
//!
//! **只有明确拿到一份结构合法、语义自洽、签名有效的策略时才可能锁界面。**
//! 网络失败时沿用有效缓存。没有有效缓存、字段非法、`min > latest`（发版时手滑）、签名不对、
//! 时间戳过期或落在未来，一律判「不强制」。
//!
//! 理由：一次 CDN 抖动或一次配置写错就让所有用户打不开软件，风险远大于有人靠断网
//! 绕过。这不是 DRM——本地软件挡不住决心，改 hosts、断网、装旧包都能绕过。它的作用
//! 是「正常路径下无法忽略」。
//!
//! ## 多源并发，按 `updatedAt` 选最新
//!
//! 只按源顺序取第一个有效策略是不够的：Gitee 镜像可能还在传上一版策略，而 GitHub
//! 已经撤销了强制。串行拿到旧的那份，会把已经该放行的用户继续锁住。所以所有源并发
//! 拉取，校验通过后按 `updatedAt` 取最新；时间戳相同保留源优先级。
//!
//! ## 本地缓存必须有 TTL，且要重新验签
//!
//! 发布方撤销强制（`enforced: false`）后，网络受限的用户（公司白名单、代理只放行
//! 特定域）会一直读到旧缓存 ⇒ **永久锁死**，而遮罩上「立即更新」走的是同一条网络，
//! 也救不回来。`graceUntil` 只管「何时开始锁」，管不到「何时停止锁」，TTL 是唯一
//! 能自愈的出口。缓存保存原始正文与签名，读回时重新验签，避免本地文件被改成
//! 「永久强制」。

use super::sources::{GITEE_REPOSITORY, GITHUB_REPOSITORY};
use base64::prelude::*;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod source;

pub(super) use source::*;

const SUPPORTED_SCHEMA: u32 = 1;

const POLICY_PREFIX: &str = "TimerBox update policy v1\n";

/// `updatedAt` 允许比本机时间快多少。系统时钟差几分钟很常见，超过这个值就当成
/// 可疑内容（fail-open），不给「把时间调到未来绕过 TTL」留口子。
const FUTURE_SKEW_SECS: i64 = 5 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePolicy {
    pub schema: u32,
    /// 本次发布的最新版本，仅用于展示与自洽校验（`min <= latest`）
    pub latest_version: String,
    /// 低于此版本的客户端必须升级后才能继续使用
    pub min_supported_version: String,
    /// 是否启用强制。发版默认 false，只有显式选择强制发版时才为 true
    #[serde(default)]
    pub enforced: bool,
    /// 缓冲截止时间（RFC 3339）。在此之前只提示、不锁
    #[serde(default)]
    pub grace_until: Option<String>,
    /// 强制遮罩上展示的原因
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// 判定结果。`Required` 才允许锁界面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    NotRequired,
    Required { message: String, min: String },
}

/// 保留验签后的原策略。宽限期和有效期可能在两次轮询之间跨过。
#[derive(Debug, Clone)]
pub(super) struct Resolution {
    pub source: &'static str,
    pub current: String,
    pub policy: UpdatePolicy,
    fetched_at: i64,
}

impl Resolution {
    fn fresh(&self, now: i64) -> bool {
        (0..=CACHE_TTL_DAYS * 86_400).contains(&(now - self.fetched_at))
            && validate_at(&self.policy, now).is_ok()
    }

    fn valid(&self, now: i64) -> bool {
        self.fresh(now)
            && self
                .policy
                .expires_at
                .as_deref()
                .and_then(parse_rfc3339)
                .is_none_or(|end| now < end)
    }

    fn minimum_at(&self, now: i64) -> Option<String> {
        if self.fresh(now)
            && let Verdict::Required { min, .. } = judge_at(&self.policy, &self.current, now)
        {
            Some(min)
        } else {
            None
        }
    }

    pub(super) fn minimum(&self) -> Option<String> {
        self.minimum_at(now_ts())
    }

    // 清单落后时不锁界面，但不能让旧安装包借此绕过已生效的最低版本。
    pub(super) fn response(&self, reachable: bool) -> Option<serde_json::Value> {
        self.response_at(reachable, now_ts())
    }

    fn response_at(&self, reachable: bool, now: i64) -> Option<serde_json::Value> {
        if !self.valid(now) {
            return None;
        }
        let required = judge_at(&self.policy, &self.current, now);
        let mandatory = reachable && matches!(required, Verdict::Required { .. });
        let mut out = serde_json::json!({
            "mandatory": mandatory,
            "min": self.policy.min_supported_version,
            "currentVersion": self.current,
            "latestVersion": self.policy.latest_version,
            "source": self.source,
        });
        if let Verdict::Required { message, .. } = required {
            out["message"] = message.into();
        } else if let Some(message) = &self.policy.message {
            out["message"] = message.clone().into();
        }
        if let Some(grace) = &self.policy.grace_until {
            out["graceUntil"] = grace.clone().into();
        }
        if let Some(end) = &self.policy.expires_at {
            out["expiresAt"] = end.clone().into();
        }
        Some(out)
    }
}

/// 本地缓存：保存原始正文与签名，读回时重新验签。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedPolicy {
    fetched_at: String,
    body: String,
    signature: String,
}

fn now_ts() -> i64 {
    chrono::Local::now().timestamp()
}

fn parse_rfc3339(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp())
}

/// 严格解析 `x.y.z` / `vX.Y.Z`。非三段数字一律返回 None（策略作废，fail-open）。
fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw.trim();
    let s = s
        .strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s);
    let mut parts = s.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// 策略自洽性校验。任何一条不满足都判 invalid（fail-open）。
fn validate_at(policy: &UpdatePolicy, now: i64) -> Result<(), String> {
    if policy.schema != SUPPORTED_SCHEMA {
        return Err(format!(
            "策略版本不支持: {}（本客户端认 {}）",
            policy.schema, SUPPORTED_SCHEMA
        ));
    }
    let Some(min) = parse_version(&policy.min_supported_version) else {
        return Err(format!("最低版本号非法: {}", policy.min_supported_version));
    };
    let Some(latest) = parse_version(&policy.latest_version) else {
        return Err(format!("最新版本号非法: {}", policy.latest_version));
    };
    if min > latest {
        // min > latest：发布侧手滑，锁了会造成「升到最新也满足不了最低要求」的死锁
        return Err(format!(
            "策略自相矛盾：最低版本 {} 高于最新版本 {}",
            policy.min_supported_version, policy.latest_version
        ));
    }

    let updated = match policy.updated_at.as_deref() {
        Some(raw) => {
            Some(parse_rfc3339(raw).ok_or_else(|| format!("updatedAt 不是合法时间: {raw}"))?)
        }
        None => None,
    };
    if let Some(updated) = updated
        && updated > now + FUTURE_SKEW_SECS
    {
        return Err("updatedAt 落在未来，拒绝该策略".into());
    }
    if let Some(raw) = policy.grace_until.as_deref() {
        let grace = parse_rfc3339(raw).ok_or_else(|| format!("graceUntil 非法: {raw}"))?;
        if let Some(updated) = updated
            && grace < updated
        {
            return Err("graceUntil 早于 updatedAt，策略不合法".into());
        }
    }
    if let Some(raw) = policy.expires_at.as_deref() {
        let expires = parse_rfc3339(raw).ok_or_else(|| format!("expiresAt 非法: {raw}"))?;
        if let Some(updated) = updated
            && expires <= updated
        {
            return Err("expiresAt 不晚于 updatedAt，策略不合法".into());
        }
    }
    Ok(())
}

/// 判定客户端是否必须更新。
///
/// 全部前置条件都满足才返回 `Required`：schema 合法、enforced、过了 graceUntil、
/// 当前版本低于 min、未过期。
pub fn judge(policy: &UpdatePolicy, current: &str) -> Verdict {
    judge_at(policy, current, now_ts())
}

fn judge_at(policy: &UpdatePolicy, current: &str, now: i64) -> Verdict {
    if validate_at(policy, now).is_err() {
        return Verdict::NotRequired;
    }
    if !policy.enforced {
        return Verdict::NotRequired;
    }
    // 缓冲期：只提示不锁
    if let Some(g) = &policy.grace_until
        && let Some(ts) = parse_rfc3339(g)
        && now < ts
    {
        return Verdict::NotRequired;
    }
    // 过期 = 策略失效（防止旧策略永久锁死）
    if let Some(e) = &policy.expires_at
        && let Some(ts) = parse_rfc3339(e)
        && now >= ts
    {
        return Verdict::NotRequired;
    }
    let Some(cur) = parse_version(current) else {
        return Verdict::NotRequired;
    };
    let Some(min) = parse_version(&policy.min_supported_version) else {
        return Verdict::NotRequired;
    };
    if cur >= min {
        return Verdict::NotRequired;
    }
    Verdict::Required {
        message: policy
            .message
            .clone()
            .unwrap_or_else(|| "当前版本已停止支持，请更新后继续使用".into()),
        min: policy.min_supported_version.clone(),
    }
}

fn policy_timestamp(policy: &UpdatePolicy) -> Option<i64> {
    policy.updated_at.as_deref().and_then(parse_rfc3339)
}

/// 相同时间戳保留已有候选（即源列表里的更高优先级），避免镜像旧策略盖回新策略。
fn prefer_policy(candidate: &UpdatePolicy, current: &UpdatePolicy) -> bool {
    match (policy_timestamp(candidate), policy_timestamp(current)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

/// 强制要求此刻能不能被满足。
///
/// `offered` 是清单里实际能下到的最新版本（清单说「已是最新」时为 `None`）。
/// 策略里的 `latest_version` 是发版时手写的，清单里的才是用户真能装到的：
/// 策略先于发版生效、或新版本被撤回时，照着它锁界面等于把用户锁在一个装不到的
/// 版本上 —— 点「立即更新」装到的还是低于最低要求的版本，重启后遮罩还在。
/// 这属于发版失误，与其它发版失误一样按 fail-open 处理。
pub fn requirement_reachable(min: &str, offered: Option<&str>) -> bool {
    let Some(offered) = offered else {
        return false;
    };
    // 清单里的版本号可能带 `v` 前缀（标签名的习惯），策略字段是严格解析过的
    let min = min.trim().trim_start_matches(['v', 'V']);
    let offered = offered.trim().trim_start_matches(['v', 'V']);
    super::sources::version_cmp(offered, min) != std::cmp::Ordering::Less
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
