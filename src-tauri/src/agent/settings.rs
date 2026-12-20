//! 模型设置与密钥。
//!
//! 非密钥部分（预设、地址、模型名、是否允许发送、超时）放在配置的 `ai` 字段里，
//! 和其它设置一起加密落盘；密钥单独放系统凭据库——配置文件、日志、前端状态里
//! 都只有「有没有配置」这一个事实。
//!
//! 首版默认预设是 Agnes AI，用户可以换成任何兼容 OpenAI 接口的服务或自定义地址。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use super::model::{ApiKey, ModelClient};
use super::registry;
use super::runtime::AgentState;
use super::types::Mode;
use crate::app_state::AppState;
use crate::cloud::client::{CloudAi, CloudClient};
use crate::cloud::store::CloudState;
use crate::config;
use crate::vault;

pub const KEY_SERVICE: &str = "TimerBox.AI";
pub const KEY_ID: &str = "model-api-key";

pub const AGNES_PRESET: &str = "agnes";
pub const CUSTOM_PRESET: &str = "custom";
/// Agnes 默认接入地址：`.com` 国内不可达（DNS 污染 / 443 超时），`.cn` 可用。
pub const AGNES_BASE_URL: &str = "https://apihub.agnes-ai.cn/v1";
pub const AGNES_MODEL: &str = "agnes-3.0-flash";

/// 工具调用形态：原生 `tools`，或写进提示词的 JSON 计划。
pub const TOOL_MODE_NATIVE: &str = "native";
pub const TOOL_MODE_JSON: &str = "json";

const MIN_TIMEOUT_SECS: u64 = 5;
const MAX_TIMEOUT_SECS: u64 = 120;
const MAX_MODEL_CHARS: usize = 120;
const MAX_KEY_CHARS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    /// `agnes` 或 `custom`
    pub preset: String,
    /// OpenAI 兼容接口的基址，如 `https://apihub.agnes-ai.cn/v1`
    pub base_url: String,
    pub model: String,
    /// 是否允许把对话内容、脱敏账号别名和时间表发给模型。关闭后只用本地规则
    pub allow_send: bool,
    pub tool_mode: String,
    pub timeout_secs: u64,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            preset: AGNES_PRESET.into(),
            base_url: AGNES_BASE_URL.into(),
            model: AGNES_MODEL.into(),
            allow_send: true,
            tool_mode: TOOL_MODE_NATIVE.into(),
            timeout_secs: 30,
        }
    }
}

impl AiSettings {
    /// 切到内置预设时把地址和模型名一起换成该预设的值；自定义预设保留用户填的内容。
    pub fn apply_preset(&mut self) {
        if self.preset == AGNES_PRESET {
            self.base_url = AGNES_BASE_URL.into();
            self.model = AGNES_MODEL.into();
        }
    }

    pub fn uses_json_tools(&self) -> bool {
        self.tool_mode == TOOL_MODE_JSON
    }
}

/// 地址规则：必须 https；本机地址允许 http（本地跑的模型）；不能带账号、密码或查询参数。
pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let parsed = Url::parse(raw)
        .map_err(|_| "模型服务地址格式不正确，应形如 https://api.example.com/v1".to_string())?;
    let loopback = match parsed.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    match parsed.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err("模型服务地址必须使用 https（本机地址可以用 http）".into()),
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("模型服务地址里不能带账号或密码".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("模型服务地址里不能带查询参数".into());
    }
    Ok(raw.trim_end_matches('/').to_string())
}

/// 界面提交的修改。只带改动的字段；`tool_mode` 不在这里，由连接测试判定。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSettingsPatch {
    pub preset: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub allow_send: Option<bool>,
    pub timeout_secs: Option<u64>,
}

pub fn apply(settings: &mut AiSettings, patch: AiSettingsPatch) -> Result<(), String> {
    if let Some(preset) = patch.preset {
        if preset != AGNES_PRESET && preset != CUSTOM_PRESET {
            return Err("未知的模型预设".into());
        }
        settings.preset = preset;
        settings.apply_preset();
    }
    if let Some(base_url) = patch.base_url {
        settings.base_url = normalize_base_url(&base_url)?;
    }
    if let Some(model) = patch.model {
        let model = model.trim();
        if model.is_empty()
            || model.chars().count() > MAX_MODEL_CHARS
            || model.chars().any(char::is_control)
        {
            return Err(format!(
                "模型名称不能为空，也不能超过 {MAX_MODEL_CHARS} 个字符"
            ));
        }
        settings.model = model.to_string();
    }
    if let Some(allow_send) = patch.allow_send {
        settings.allow_send = allow_send;
    }
    if let Some(timeout_secs) = patch.timeout_secs {
        if !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&timeout_secs) {
            return Err(format!(
                "超时时间应在 {MIN_TIMEOUT_SECS} 到 {MAX_TIMEOUT_SECS} 秒之间"
            ));
        }
        settings.timeout_secs = timeout_secs;
    }
    Ok(())
}

/// 自己的密钥这条路走不走得通：`Err` 是走不通的原因（关闭了发送、凭据库出错），
/// `Ok(None)` 是用户没填。
fn own_key(settings: &AiSettings) -> Result<Option<ApiKey>, String> {
    if !settings.allow_send {
        return Err("已关闭「允许发送任务描述」，当前只用本地规则".into());
    }
    match ApiKey::load() {
        Ok(key) => Ok(key.filter(|key| !key.is_empty())),
        Err(e) => Err(format!("系统凭据库不可用，当前只用本地规则：{e}")),
    }
}

/// 这一轮模型请求走哪条路。
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ModelSource {
    /// 用户自己填的密钥，直连
    Key,
    /// 已配对的云端转发，不用自己配置
    Cloud,
    /// 没有可用的模型，只用本地规则
    None,
}

/// 云端愿意提供的模型服务。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloudAiInfo {
    pub model: String,
    /// 每个账号每天能转发多少次请求；0 表示不限
    pub daily_limit: u32,
}

/// 探测结果：这台云端能不能转发模型请求。
#[derive(Debug, Clone)]
pub enum CloudAiProbe {
    Offered(CloudAi),
    /// 云端版本过旧，或者服务器上没配上游密钥
    NotOffered,
    Unreachable(String),
}

/// 同一台云端的探测结果，一段时间内不重复问——每轮对话都先去问一遍太浪费。
pub(crate) struct CachedAi {
    origin: String,
    token: String,
    at: Instant,
    ttl: Duration,
    probe: CloudAiProbe,
}

const OFFER_TTL: Duration = Duration::from_secs(600);
/// 连不上多半是一阵子的事，很快就该再试
const UNREACHABLE_TTL: Duration = Duration::from_secs(60);
/// 设置页读状态时的探测超时：云端不通也不能让页面干等
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// 发对话前的探测超时。宁可多等几秒拿到模型，也别白白退回本地规则
pub(super) const SEND_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// 云端额度按北京时间零点清零：这边的「今天用完了」也按同一天算。
pub(super) fn beijing_today() -> chrono::NaiveDate {
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("东八区是合法的时区偏移");
    chrono::Utc::now().with_timezone(&offset).date_naive()
}

/// 一轮模型请求怎么发。
pub enum Resolved {
    /// 只用本地规则，带上原因
    Local(String),
    /// 用户自己填了密钥：直连，优先于云端
    OwnKey(ApiKey),
    /// 已配对且云端愿意转发
    Cloud {
        client: CloudClient,
        token: String,
        ai: CloudAi,
    },
}

/// 决定模型请求走哪条路。自己的密钥优先——用户特意填了，就是想用自己的；
/// 没填就看已配对的云端愿不愿意转发；都不行就只用本地规则，并说明原因。
pub fn resolve(
    state: &AppState,
    mem: &AgentState,
    settings: &AiSettings,
    probe_timeout: Duration,
) -> Resolved {
    match own_key(settings) {
        Ok(Some(key)) => return Resolved::OwnKey(key),
        Ok(None) => {}
        Err(reason) => return Resolved::Local(reason),
    }
    let cloud = crate::cloud::store::load(&state.data_dir);
    if !cloud.paired() {
        return Resolved::Local(
            "还没连接云端账号，当前只用本地规则；连接后模型自动可用，不用自己配置".into(),
        );
    }
    // 今天已经用过额度、云端明确说用完了：到北京时间零点之前不再去打它
    if mem.quota_exhausted_today() {
        return Resolved::Local(
            "这个账号今天的 AI 额度已用完（明天零点恢复），当前只用本地规则".into(),
        );
    }
    match cloud_ai(mem, &cloud, probe_timeout) {
        CloudAiProbe::Offered(ai) => {
            // 云端那边还要再去问上游，超时比直连多留一些
            let timeout = Duration::from_secs(settings.timeout_secs.clamp(5, 120) + 10);
            match CloudClient::with_timeout(&cloud.server_origin(), &cloud.token, timeout) {
                Ok(client) => Resolved::Cloud {
                    client,
                    token: cloud.token.clone(),
                    ai,
                },
                Err(e) => Resolved::Local(format!("连不上云端，当前只用本地规则：{e}")),
            }
        }
        CloudAiProbe::NotOffered => {
            Resolved::Local("云端版本过旧或没有启用 AI 服务，当前只用本地规则".into())
        }
        CloudAiProbe::Unreachable(e) => {
            Resolved::Local(format!("暂时连不上云端，当前只用本地规则：{e}"))
        }
    }
}

/// 问一次 `/api/meta`（有缓存就用缓存）：这台云端愿不愿意转发模型请求。
fn cloud_ai(mem: &AgentState, cloud: &CloudState, timeout: Duration) -> CloudAiProbe {
    let now = Instant::now();
    let origin = cloud.server_origin();
    if let Some(cached) = mem
        .cloud_ai
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|cached| {
            cached.origin == origin
                && cached.token == cloud.token
                && now.duration_since(cached.at) < cached.ttl
        })
    {
        return cached.probe.clone();
    }
    let probe = match CloudClient::with_timeout(&origin, &cloud.token, timeout) {
        Ok(client) => match client.meta() {
            Ok(meta) => meta
                .ai
                .map_or(CloudAiProbe::NotOffered, CloudAiProbe::Offered),
            Err(e) => CloudAiProbe::Unreachable(e),
        },
        Err(e) => CloudAiProbe::Unreachable(e),
    };
    *mem.cloud_ai.lock().unwrap_or_else(|e| e.into_inner()) = Some(CachedAi {
        origin,
        token: cloud.token.clone(),
        at: now,
        ttl: if matches!(probe, CloudAiProbe::Unreachable(_)) {
            UNREACHABLE_TTL
        } else {
            OFFER_TTL
        },
        probe: probe.clone(),
    });
    probe
}

/// 云端刚刚说没有这个接口：缓存的「它支持 AI」不作数了，下次重新问。
pub fn forget_cloud_ai(mem: &AgentState) {
    *mem.cloud_ai.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// 设置页看到的样子。密钥只以「是否已配置」出现。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AiSettingsView {
    pub preset: String,
    pub base_url: String,
    pub model: String,
    pub allow_send: bool,
    pub tool_mode: String,
    pub timeout_secs: u64,
    pub has_api_key: bool,
    pub mode: Mode,
    /// 这一轮模型请求走哪条路
    pub source: ModelSource,
    /// 走云端转发时，云端提供的模型和每日额度
    pub cloud: Option<CloudAiInfo>,
    /// 使用本地规则的原因；模型可用时为空
    pub reason: String,
}

pub fn view(
    state: &AppState,
    mem: &AgentState,
    settings: &AiSettings,
) -> Result<AiSettingsView, String> {
    let has_api_key = ApiKey::load()?.is_some_and(|key| !key.is_empty());
    let (mode, reason, source, cloud) = match resolve(state, mem, settings, PROBE_TIMEOUT) {
        Resolved::OwnKey(_) => (Mode::Model, String::new(), ModelSource::Key, None),
        Resolved::Cloud { ai, .. } => (
            Mode::Model,
            String::new(),
            ModelSource::Cloud,
            Some(CloudAiInfo {
                model: ai.model,
                daily_limit: ai.daily_limit,
            }),
        ),
        Resolved::Local(reason) => (Mode::Local, reason, ModelSource::None, None),
    };
    Ok(AiSettingsView {
        preset: settings.preset.clone(),
        base_url: settings.base_url.clone(),
        model: settings.model.clone(),
        allow_send: settings.allow_send,
        tool_mode: settings.tool_mode.clone(),
        timeout_secs: settings.timeout_secs,
        has_api_key,
        mode,
        source,
        cloud,
        reason,
    })
}

fn read_settings(state: &AppState) -> AiSettings {
    state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .ai
        .clone()
}

fn write_settings(
    state: &AppState,
    edit: impl FnOnce(&mut AiSettings) -> Result<(), String>,
) -> Result<(), String> {
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = current.clone();
    // 校验失败时不落盘也不动内存里的配置
    edit(&mut cfg.ai)?;
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    *current = cfg;
    Ok(())
}

/// 保存界面提交的修改。
pub fn update_core(
    state: &AppState,
    mem: &AgentState,
    patch: AiSettingsPatch,
) -> Result<AiSettingsView, String> {
    write_settings(state, |settings| apply(settings, patch))?;
    view(state, mem, &read_settings(state))
}

/// 记下连接测试判定的工具调用形态。
pub fn set_tool_mode_core(state: &AppState, tool_mode: &str) -> Result<(), String> {
    write_settings(state, |settings| {
        settings.tool_mode = tool_mode.to_string();
        Ok(())
    })
}

pub fn set_api_key_core(
    state: &AppState,
    mem: &AgentState,
    key: &str,
) -> Result<AiSettingsView, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("API Key 不能为空".into());
    }
    if key.chars().count() > MAX_KEY_CHARS || key.chars().any(char::is_whitespace) {
        return Err("API Key 的格式不对：不应包含空白字符".into());
    }
    vault::set(KEY_SERVICE, KEY_ID, key)?;
    view(state, mem, &read_settings(state))
}

pub fn clear_api_key_core(state: &AppState, mem: &AgentState) -> Result<AiSettingsView, String> {
    vault::delete(KEY_SERVICE, KEY_ID)?;
    view(state, mem, &read_settings(state))
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AiTestResult {
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub model: Option<String>,
    /// 这次测试判定的工具调用形态
    pub tool_mode: Option<String>,
    /// 结果说明，面向用户
    pub message: String,
}

/// 用保存的设置真发一条极短的请求，走的是这一轮实际会走的那条路：自己的密钥直连，
/// 或者经已配对的云端转发。先带 `tools` 探一次；服务端拒绝这个参数就再不带 `tools`
/// 试一次，确认是参数的问题而不是密钥或网络，才把 JSON 形态记进设置。
pub fn test_core(state: &AppState, mem: &AgentState) -> AiTestResult {
    let settings = read_settings(state);
    let (client, note) = match resolve(state, mem, &settings, PROBE_TIMEOUT) {
        Resolved::Local(reason) => return failure(&reason),
        Resolved::OwnKey(key) => match ModelClient::open(&settings, key) {
            Ok(client) => (client, ""),
            Err(e) => return failure(&e.user_message()),
        },
        Resolved::Cloud { client, token, ai } => (
            ModelClient::open_cloud(client, token, &ai.model),
            "经云端账号转发，不需要自己配置密钥。",
        ),
    };
    let started = Instant::now();
    match client.ping(registry::openai_tools()) {
        Ok(_) => {
            let latency = started.elapsed();
            let _ = set_tool_mode_core(state, TOOL_MODE_NATIVE);
            success(latency, client.model(), TOOL_MODE_NATIVE, note)
        }
        Err(e) if e.cloud_is_outdated() => {
            forget_cloud_ai(mem);
            failure(&e.user_message())
        }
        Err(e) if e.rejects_request() => {
            let started = Instant::now();
            match client.ping(Vec::new()) {
                Ok(_) => {
                    let latency = started.elapsed();
                    let _ = set_tool_mode_core(state, TOOL_MODE_JSON);
                    success(
                        latency,
                        client.model(),
                        TOOL_MODE_JSON,
                        "这个服务不支持原生工具调用，已切换为 JSON 模式。",
                    )
                }
                Err(e) => failure(&e.user_message()),
            }
        }
        Err(e) => failure(&e.user_message()),
    }
}

fn success(latency: Duration, model: &str, tool_mode: &str, note: &str) -> AiTestResult {
    AiTestResult {
        ok: true,
        latency_ms: Some(latency.as_millis() as u64),
        model: Some(model.to_string()),
        tool_mode: Some(tool_mode.to_string()),
        message: if note.is_empty() {
            "连接成功。".into()
        } else {
            format!("连接成功。{note}")
        },
    }
}

fn failure(message: &str) -> AiTestResult {
    AiTestResult {
        ok: false,
        latency_ms: None,
        model: None,
        tool_mode: None,
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> (AppState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("timerbox_ai_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = config::AppConfig::default();
        config::save(&dir, &cfg).unwrap();
        (AppState::new(dir.clone(), cfg), dir)
    }

    #[test]
    fn default_preset_is_agnes_and_old_configs_get_it_too() {
        let settings = AiSettings::default();
        assert_eq!(settings.preset, AGNES_PRESET);
        assert_eq!(settings.base_url, "https://apihub.agnes-ai.cn/v1");
        assert_eq!(settings.model, "agnes-3.0-flash");
        assert!(settings.allow_send);
        // 升级前的配置没有 ai 字段：读出来必须是默认值，而不是读不出来
        let cfg: config::AppConfig =
            serde_json::from_str(r#"{"schema":3,"accounts":[],"tasks":[]}"#).unwrap();
        assert_eq!(cfg.ai, settings);
        let round: config::AppConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(round.ai, settings);
    }

    #[test]
    fn base_url_rules() {
        assert_eq!(
            normalize_base_url(" https://api.example.com/v1/ ").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/v1").unwrap(),
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            normalize_base_url("http://localhost:1234").unwrap(),
            "http://localhost:1234"
        );
        assert!(
            normalize_base_url("http://api.example.com/v1").is_err(),
            "非本机地址必须 https"
        );
        assert!(normalize_base_url("https://user:pass@api.example.com/v1").is_err());
        assert!(normalize_base_url("https://api.example.com/v1?x=1").is_err());
        assert!(normalize_base_url("不是地址").is_err());
        assert!(normalize_base_url("ftp://api.example.com").is_err());
    }

    #[test]
    fn patch_validates_and_preset_resets_endpoint() {
        let mut settings = AiSettings::default();
        apply(
            &mut settings,
            AiSettingsPatch {
                base_url: Some("http://127.0.0.1:8080/v1".into()),
                model: Some(" local-model ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(settings.base_url, "http://127.0.0.1:8080/v1");
        assert_eq!(settings.model, "local-model");
        // 切回内置预设：地址和模型名跟着回去
        apply(
            &mut settings,
            AiSettingsPatch {
                preset: Some(AGNES_PRESET.into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(settings.base_url, AGNES_BASE_URL);
        assert_eq!(settings.model, AGNES_MODEL);

        for (patch, why) in [
            (
                AiSettingsPatch {
                    preset: Some("other".into()),
                    ..Default::default()
                },
                "预设",
            ),
            (
                AiSettingsPatch {
                    base_url: Some("http://example.com".into()),
                    ..Default::default()
                },
                "https",
            ),
            (
                AiSettingsPatch {
                    model: Some("  ".into()),
                    ..Default::default()
                },
                "模型名称",
            ),
            (
                AiSettingsPatch {
                    timeout_secs: Some(1),
                    ..Default::default()
                },
                "超时",
            ),
        ] {
            let err = apply(&mut AiSettings::default(), patch).unwrap_err();
            assert!(err.contains(why), "{err}");
        }
    }

    #[test]
    fn mode_falls_back_to_local_rules_with_a_reason() {
        let _guard = crate::agent::test_support::serial();
        let (state, _dir) = state();
        let mem = AgentState::default();
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        let settings = AiSettings::default();
        // 没填密钥也没连接云端：提示的是「连接后不用配置」，而不是「去配置密钥」
        assert!(matches!(
            resolve(&state, &mem, &settings, PROBE_TIMEOUT),
            Resolved::Local(ref r) if r.contains("还没连接云端账号")
        ));
        vault::set(KEY_SERVICE, KEY_ID, "sk-test").unwrap();
        assert!(matches!(
            resolve(&state, &mem, &settings, PROBE_TIMEOUT),
            Resolved::OwnKey(_)
        ));
        let mut off = settings.clone();
        off.allow_send = false;
        assert!(matches!(
            resolve(&state, &mem, &off, PROBE_TIMEOUT),
            Resolved::Local(ref r) if r.contains("允许发送")
        ));
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    }

    /// 密钥只以「有没有」出现：设置视图和配置落盘里都找不到明文。
    #[test]
    fn key_lives_only_in_the_credential_store() {
        let _guard = crate::agent::test_support::serial();
        let (state, dir) = state();
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        assert!(
            !view(&state, &AgentState::default(), &read_settings(&state))
                .unwrap()
                .has_api_key
        );
        assert!(set_api_key_core(&state, &AgentState::default(), "   ").is_err());
        assert!(set_api_key_core(&state, &AgentState::default(), "sk with space").is_err());
        let shown = set_api_key_core(&state, &AgentState::default(), " sk-sentinel-key ").unwrap();
        assert!(shown.has_api_key);
        assert_eq!(
            vault::get(KEY_SERVICE, KEY_ID).unwrap().as_deref(),
            Some("sk-sentinel-key")
        );
        assert!(
            !serde_json::to_string(&shown)
                .unwrap()
                .contains("sk-sentinel-key")
        );
        let on_disk = std::fs::read(dir.join("config.dat")).unwrap();
        assert!(
            !on_disk
                .windows(b"sk-sentinel".len())
                .any(|window| *window == *b"sk-sentinel"),
            "配置文件里不能有密钥"
        );
        let cleared = clear_api_key_core(&state, &AgentState::default()).unwrap();
        assert!(!cleared.has_api_key);
        assert_eq!(vault::get(KEY_SERVICE, KEY_ID).unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_survive_a_save_and_tool_mode_is_recorded() {
        let (state, dir) = state();
        let shown = update_core(
            &state,
            &AgentState::default(),
            AiSettingsPatch {
                allow_send: Some(false),
                timeout_secs: Some(45),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!shown.allow_send);
        assert_eq!(shown.timeout_secs, 45);
        assert_eq!(config::load(&dir).ai.timeout_secs, 45);
        assert!(!state.config.lock().unwrap().ai.allow_send);
        set_tool_mode_core(&state, TOOL_MODE_JSON).unwrap();
        assert!(read_settings(&state).uses_json_tools());
        assert!(
            update_core(
                &state,
                &AgentState::default(),
                AiSettingsPatch {
                    timeout_secs: Some(999),
                    ..Default::default()
                }
            )
            .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 没有自己的密钥、也没连接云端：直接说明原因，不发任何请求。
    #[test]
    fn connection_test_explains_when_no_model_is_available_without_sending_anything() {
        let _guard = crate::agent::test_support::serial();
        let (state, dir) = state();
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        let result = test_core(&state, &AgentState::default());
        assert!(!result.ok);
        assert!(
            result.message.contains("还没连接云端账号"),
            "{}",
            result.message
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 连接测试走真实 HTTP：先带 `tools` 探一次，被拒就去掉 `tools` 再试，
    /// 并把判定的形态记进设置。
    #[test]
    fn connection_test_detects_tool_support_over_real_http() {
        use crate::agent::test_support::{fake_model, say, serial};
        use axum::http::StatusCode;
        let _guard = serial();
        let (native_origin, native) = fake_model(vec![say("pong")], StatusCode::OK, false);
        let (json_origin, json) = fake_model(vec![say("pong")], StatusCode::OK, true);
        let (rejected_origin, _rejected) = fake_model(
            vec![serde_json::json!({"error": {"message": "Incorrect API key provided"}})],
            StatusCode::UNAUTHORIZED,
            false,
        );
        let (state, dir) = state();
        vault::set(KEY_SERVICE, KEY_ID, "sk-test").unwrap();

        state.config.lock().unwrap().ai.base_url = native_origin.clone();
        let result = test_core(&state, &AgentState::default());
        assert!(result.ok, "{}", result.message);
        assert_eq!(result.tool_mode.as_deref(), Some(TOOL_MODE_NATIVE));
        assert!(result.latency_ms.is_some());
        assert_eq!(native.bodies().len(), 1, "原生形态一次就通");

        state.config.lock().unwrap().ai.base_url = json_origin.clone();
        let result = test_core(&state, &AgentState::default());
        assert!(result.ok, "{}", result.message);
        assert_eq!(result.tool_mode.as_deref(), Some(TOOL_MODE_JSON));
        assert!(result.message.contains("JSON"));
        assert_eq!(state.config.lock().unwrap().ai.tool_mode, TOOL_MODE_JSON);
        let bodies = json.bodies();
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0].contains("\"tools\"") && !bodies[1].contains("\"tools\""));

        state.config.lock().unwrap().ai.base_url = rejected_origin.clone();
        let result = test_core(&state, &AgentState::default());
        assert!(!result.ok);
        assert!(result.message.contains("密钥"), "{}", result.message);
        assert!(result.tool_mode.is_none(), "失败时不该改动工具形态");

        for server in [native.bodies(), json.bodies()] {
            for body in server {
                assert!(!body.contains("sk-test"), "密钥只该在请求头里");
                assert!(body.contains("\"max_tokens\":8"), "探测请求要尽量短");
            }
        }
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
