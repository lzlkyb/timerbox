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
use super::types::Mode;
use crate::app_state::AppState;
use crate::config;
use crate::vault;

pub const KEY_SERVICE: &str = "TimerBox.AI";
pub const KEY_ID: &str = "model-api-key";

pub const AGNES_PRESET: &str = "agnes";
pub const CUSTOM_PRESET: &str = "custom";
pub const AGNES_BASE_URL: &str = "https://apihub.agnes-ai.com/v1";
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
    /// OpenAI 兼容接口的基址，如 `https://apihub.agnes-ai.com/v1`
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

/// 当前实际使用的模式，以及用本地规则时的原因。
pub fn effective_mode(settings: &AiSettings) -> (Mode, String) {
    if !settings.allow_send {
        return (
            Mode::Local,
            "已关闭「允许发送任务描述」，当前只用本地规则".into(),
        );
    }
    match ApiKey::load() {
        Ok(Some(key)) if !key.is_empty() => (Mode::Model, String::new()),
        Ok(_) => (Mode::Local, "需要配置密钥：当前只用本地规则".into()),
        Err(e) => (
            Mode::Local,
            format!("系统凭据库不可用，当前只用本地规则：{e}"),
        ),
    }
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
    /// 使用本地规则的原因；模型可用时为空
    pub reason: String,
}

pub fn view(settings: &AiSettings) -> Result<AiSettingsView, String> {
    let has_api_key = ApiKey::load()?.is_some_and(|key| !key.is_empty());
    let (mode, reason) = effective_mode(settings);
    Ok(AiSettingsView {
        preset: settings.preset.clone(),
        base_url: settings.base_url.clone(),
        model: settings.model.clone(),
        allow_send: settings.allow_send,
        tool_mode: settings.tool_mode.clone(),
        timeout_secs: settings.timeout_secs,
        has_api_key,
        mode,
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
pub fn update_core(state: &AppState, patch: AiSettingsPatch) -> Result<AiSettingsView, String> {
    write_settings(state, |settings| apply(settings, patch))?;
    view(&read_settings(state))
}

/// 记下连接测试判定的工具调用形态。
pub fn set_tool_mode_core(state: &AppState, tool_mode: &str) -> Result<(), String> {
    write_settings(state, |settings| {
        settings.tool_mode = tool_mode.to_string();
        Ok(())
    })
}

pub fn set_api_key_core(state: &AppState, key: &str) -> Result<AiSettingsView, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("API Key 不能为空".into());
    }
    if key.chars().count() > MAX_KEY_CHARS || key.chars().any(char::is_whitespace) {
        return Err("API Key 的格式不对：不应包含空白字符".into());
    }
    vault::set(KEY_SERVICE, KEY_ID, key)?;
    view(&read_settings(state))
}

pub fn clear_api_key_core(state: &AppState) -> Result<AiSettingsView, String> {
    vault::delete(KEY_SERVICE, KEY_ID)?;
    view(&read_settings(state))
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

/// 用保存的设置和密钥真发一条极短的请求。先带 `tools` 探一次；服务端拒绝这个参数就
/// 再不带 `tools` 试一次，确认是参数的问题而不是密钥或网络，才把 JSON 形态记进设置。
pub fn test_core(state: &AppState) -> AiTestResult {
    let settings = read_settings(state);
    let key = match ApiKey::load() {
        Ok(Some(key)) if !key.is_empty() => key,
        Ok(_) => return failure("需要先填写 API Key"),
        Err(e) => return failure(&format!("读取系统凭据库失败：{e}")),
    };
    let client = match ModelClient::open(&settings, key) {
        Ok(client) => client,
        Err(e) => return failure(&e.user_message()),
    };
    let started = Instant::now();
    match client.ping(registry::openai_tools()) {
        Ok(_) => {
            let latency = started.elapsed();
            let _ = set_tool_mode_core(state, TOOL_MODE_NATIVE);
            success(latency, client.model(), TOOL_MODE_NATIVE, "")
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
        assert_eq!(settings.base_url, "https://apihub.agnes-ai.com/v1");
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
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        let settings = AiSettings::default();
        assert!(
            matches!(effective_mode(&settings), (Mode::Local, ref r) if r.contains("需要配置密钥"))
        );
        vault::set(KEY_SERVICE, KEY_ID, "sk-test").unwrap();
        assert_eq!(effective_mode(&settings), (Mode::Model, String::new()));
        let mut off = settings.clone();
        off.allow_send = false;
        assert!(matches!(effective_mode(&off), (Mode::Local, ref r) if r.contains("允许发送")));
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
    }

    /// 密钥只以「有没有」出现：设置视图和配置落盘里都找不到明文。
    #[test]
    fn key_lives_only_in_the_credential_store() {
        let _guard = crate::agent::test_support::serial();
        let (state, dir) = state();
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        assert!(!view(&read_settings(&state)).unwrap().has_api_key);
        assert!(set_api_key_core(&state, "   ").is_err());
        assert!(set_api_key_core(&state, "sk with space").is_err());
        let shown = set_api_key_core(&state, " sk-sentinel-key ").unwrap();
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
        let cleared = clear_api_key_core(&state).unwrap();
        assert!(!cleared.has_api_key);
        assert_eq!(vault::get(KEY_SERVICE, KEY_ID).unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_survive_a_save_and_tool_mode_is_recorded() {
        let (state, dir) = state();
        let shown = update_core(
            &state,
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
                AiSettingsPatch {
                    timeout_secs: Some(999),
                    ..Default::default()
                }
            )
            .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connection_test_reports_missing_key_without_sending_anything() {
        let _guard = crate::agent::test_support::serial();
        let (state, dir) = state();
        vault::delete(KEY_SERVICE, KEY_ID).unwrap();
        let result = test_core(&state);
        assert!(!result.ok);
        assert!(result.message.contains("API Key"), "{}", result.message);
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
        let result = test_core(&state);
        assert!(result.ok, "{}", result.message);
        assert_eq!(result.tool_mode.as_deref(), Some(TOOL_MODE_NATIVE));
        assert!(result.latency_ms.is_some());
        assert_eq!(native.bodies().len(), 1, "原生形态一次就通");

        state.config.lock().unwrap().ai.base_url = json_origin.clone();
        let result = test_core(&state);
        assert!(result.ok, "{}", result.message);
        assert_eq!(result.tool_mode.as_deref(), Some(TOOL_MODE_JSON));
        assert!(result.message.contains("JSON"));
        assert_eq!(state.config.lock().unwrap().ai.tool_mode, TOOL_MODE_JSON);
        let bodies = json.bodies();
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0].contains("\"tools\"") && !bodies[1].contains("\"tools\""));

        state.config.lock().unwrap().ai.base_url = rejected_origin.clone();
        let result = test_core(&state);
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
