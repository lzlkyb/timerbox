//! 启动配置：全部来自环境变量。密钥只给路径，不读进日志。

use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::Arc;

use crate::zepp::{ZeppCooldown, ZeppEgressConfig};

#[derive(Debug, Clone)]
pub struct Config {
    /// 监听地址，容器里是 `0.0.0.0:3000`
    pub bind: String,
    /// SQLite 文件路径
    pub db: PathBuf,
    /// 主密钥文件：32 字节原始内容、64 位十六进制或 base64 都认
    pub master_key: PathBuf,
    /// 对外地址，用来拼邀请链接
    pub public_url: String,
    /// 反代之后一律用 https，Cookie 带 Secure
    pub secure_cookies: bool,
    /// 首次启动时创建管理员；租户已存在时不再改密码
    pub admin_email: Option<String>,
    pub admin_password: Option<String>,
    /// 仅开发/测试：密钥文件不存在时用进程内随机密钥（重启后已存凭据解不开）
    pub ephemeral_key: bool,
    /// 仅开发/测试：放行回环与内网地址，让 mock 上游能跑。生产必须关。
    pub allow_private_sites: bool,
    /// Zepp 接口地址。生产用默认常量；测试指向 mock。
    pub zepp: ZeppEndpoints,
    /// Zepp 登录被上游限流（429）后的全站冷却。进程内存态，`Config` 克隆共享同一份；
    /// 测试各自新建配置，互不影响。
    pub zepp_cooldown: Arc<ZeppCooldown>,
    /// Zepp 出站出口池。默认只有 `direct`（本机直连）；可经 `TIMERBOX_ZEPP_EGRESSES`
    /// 追加 `socks5://` / `http://` 代理出口，多个出口之间按账号固定绑定、各自独立冷却。
    pub zepp_egresses: ZeppEgressConfig,
    #[cfg(test)]
    pub daily_mock: Option<String>,
    /// 系统发信邮箱：开放注册的验证码从这里发。没配就不能开开放注册。
    pub smtp: Option<SmtpSettings>,
    /// 库里没设过注册方式时的默认值：invite | open | closed
    pub registration_default: String,
    /// `/metrics` 的 Bearer 口令。`None` = 不提供这个端点（404）。
    ///
    /// 刻意做成「没配就没有」而不是「没配就放行」：漏配一次不该等于把租户数、
    /// 设备数、凭据数、失败率公开一次。
    pub metrics_token: Option<String>,
    /// 云端自带的模型服务（把桌面端 AI 管家的请求转发给上游）。`None` = 没启用：
    /// 转发接口不存在，`/api/meta` 里也没有 `ai` 字段。上游密钥只在这里，见 [`crate::web_ai`]。
    pub ai: Option<crate::web_ai::Upstream>,
    /// 支付宝个人收款码图片（data URL）。来自 `TIMERBOX_ALIPAY_QR_IMAGE`（图片路径或 data URL）。
    /// 只用于支付弹窗展示，不是秘密；没配时支付弹窗不显示二维码并提示联系管理员。
    pub alipay_qr: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ZeppEndpoints {
    pub api_user: String,
    pub account: String,
    /// 用 `login_token` 换新 `app_token` 的轻量接口（`/v1/client/app_tokens`）。
    pub account_cn: String,
    pub mifit: String,
}

impl Default for ZeppEndpoints {
    fn default() -> Self {
        Self {
            api_user: "https://api-user.zepp.com".into(),
            account: "https://account.huami.com".into(),
            account_cn: "https://account-cn.huami.com".into(),
            mifit: "https://api-mifit-cn.huami.com".into(),
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let bind = env_or("TIMERBOX_BIND", "0.0.0.0:3000");
        let db = PathBuf::from(env_or("TIMERBOX_DB", "data/timerbox.db"));
        let master_key = PathBuf::from(env_or("TIMERBOX_MASTER_KEY", "secrets/master.key"));
        let public_url = env_or("TIMERBOX_PUBLIC_URL", "http://127.0.0.1:3000");
        let secure_cookies = match std::env::var("TIMERBOX_SECURE_COOKIES") {
            Ok(v) => parse_bool(&v)?,
            // 没有反代、直连 http 的本地调试才关
            Err(_) => !public_url.starts_with("http://127.0.0.1"),
        };
        let admin_email = non_empty("TIMERBOX_ADMIN_EMAIL");
        let admin_password = non_empty("TIMERBOX_ADMIN_PASSWORD");
        if admin_email.is_some() != admin_password.is_some() {
            bail!("TIMERBOX_ADMIN_EMAIL 与 TIMERBOX_ADMIN_PASSWORD 必须同时给");
        }
        if let Some(pw) = &admin_password
            && pw.chars().count() < 12
        {
            bail!("管理员初始密码至少 12 位");
        }
        Ok(Self {
            bind,
            db,
            master_key,
            public_url: public_url.trim_end_matches('/').to_string(),
            secure_cookies,
            admin_email: admin_email.map(|e| crate::auth::normalize_email(&e)),
            admin_password,
            ephemeral_key: std::env::var("TIMERBOX_ALLOW_EPHEMERAL_KEY")
                .is_ok_and(|v| parse_bool(&v).unwrap_or(false)),
            allow_private_sites: std::env::var("TIMERBOX_ALLOW_PRIVATE_SITES")
                .is_ok_and(|v| parse_bool(&v).unwrap_or(false)),
            zepp: ZeppEndpoints::default(),
            zepp_cooldown: Default::default(),
            zepp_egresses: crate::zepp::ZeppEgressConfig::from_env()?,
            #[cfg(test)]
            daily_mock: None,
            smtp: parse_smtp_env()?,
            registration_default: {
                let v = env_or("TIMERBOX_REGISTRATION", "invite");
                match v.as_str() {
                    "open" | "closed" => v,
                    _ => "invite".to_string(),
                }
            },
            metrics_token: non_empty("TIMERBOX_METRICS_TOKEN"),
            ai: crate::web_ai::Upstream::from_env()?,
            alipay_qr: load_qr_image()?,
        })
    }

    /// 邀请链接：`https://域名/join?code=XXXX`
    pub fn join_url(&self, code: &str) -> String {
        format!("{}/join?code={code}", self.public_url)
    }
}

/// 系统发信邮箱。
#[derive(Debug, Clone)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub from: String,
    /// tls | starttls | none
    pub security: String,
}

/// `smtp://user:pass@host:587?security=starttls`；`smtps://` 表示 465 隐式 TLS。
/// 必须同时给出 `TIMERBOX_SMTP_FROM`。
fn parse_smtp_env() -> Result<Option<SmtpSettings>> {
    let raw = non_empty("TIMERBOX_SMTP_URL");
    let from = non_empty("TIMERBOX_SMTP_FROM");
    match (raw, from) {
        (None, None) => Ok(None),
        (Some(raw), Some(from)) => {
            let url = url::Url::parse(&raw)
                .map_err(|_| anyhow::anyhow!("TIMERBOX_SMTP_URL 不是合法 URL"))?;
            let host = url
                .host_str()
                .ok_or_else(|| anyhow::anyhow!("TIMERBOX_SMTP_URL 缺少主机名"))?
                .to_string();
            let (username, password) = match url.password() {
                Some(p) => (url.username().to_string(), p.to_string()),
                None => (String::new(), String::new()),
            };
            let security = match url.query_pairs().find(|(k, _)| k == "security") {
                Some((_, v)) => v.to_string(),
                None if url.scheme() == "smtps" => "tls".to_string(),
                None => "starttls".to_string(),
            };
            if !matches!(security.as_str(), "tls" | "starttls" | "none") {
                bail!("TIMERBOX_SMTP_URL 的 security 只能是 tls / starttls / none");
            }
            let port = url.port().unwrap_or(match security.as_str() {
                "tls" => 465,
                "none" => 25,
                _ => 587,
            });
            Ok(Some(SmtpSettings {
                host,
                port,
                username,
                password,
                from,
                security,
            }))
        }
        _ => bail!("TIMERBOX_SMTP_URL 与 TIMERBOX_SMTP_FROM 必须同时给"),
    }
}

/// 读取支付宝收款码图片：`TIMERBOX_ALIPAY_QR_IMAGE` 可以是图片文件路径（png/jpg/jpeg/webp），
/// 也可以直接是 `data:image/...`。读取失败直接报错（配置错了早发现，别等支付弹窗空白）。
fn load_qr_image() -> Result<Option<String>> {
    let Some(raw) = non_empty("TIMERBOX_ALIPAY_QR_IMAGE") else {
        return Ok(None);
    };
    if raw.starts_with("data:image/") {
        if raw.len() > 700_000 {
            bail!("TIMERBOX_ALIPAY_QR_IMAGE 的 data URL 过大（上限约 512 KB）");
        }
        return Ok(Some(raw));
    }
    let path = std::path::Path::new(&raw);
    let bytes = std::fs::read(path)
        .map_err(|e| anyhow::anyhow!("读取支付宝收款码图片失败 {}：{e}", path.display()))?;
    if bytes.len() > 512 * 1024 {
        bail!("支付宝收款码图片超过 512 KB，请压缩后再放");
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "png" => "image/png",
        _ => bail!(
            "支付宝收款码图片只支持 png / jpg / webp：{}",
            path.display()
        ),
    };
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Some(format!("data:{mime};base64,{encoded}")))
}

pub(crate) fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

pub(crate) fn non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_bool(v: &str) -> Result<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(anyhow::anyhow!("看不懂的布尔值: {other}")),
    }
}

/// 测试与本地调试用的最小配置。
pub fn for_tests(db: PathBuf, master_key: PathBuf) -> Config {
    Config {
        bind: "127.0.0.1:0".into(),
        db,
        master_key,
        public_url: "http://127.0.0.1".into(),
        secure_cookies: false,
        admin_email: None,
        admin_password: None,
        ephemeral_key: true,
        allow_private_sites: true,
        zepp: ZeppEndpoints::default(),
        zepp_cooldown: Default::default(),
        zepp_egresses: Default::default(),
        #[cfg(test)]
        daily_mock: None,
        smtp: None,
        registration_default: "invite".into(),
        metrics_token: None,
        ai: None,
        alipay_qr: None,
    }
}

/// 密钥文件不存在时给出的提示：让人知道下一步该敲什么。
pub const MASTER_KEY_HINT: &str =
    "生成主密钥：openssl rand -out secrets/master.key 32 && chmod 400 secrets/master.key";
