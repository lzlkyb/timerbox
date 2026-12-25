//! 会员计费：订单、支付宝个人收款码查账、金额偏移匹配与幂等结算。
//!
//! 方案见 `docs/云端付费会员制方案.md` §6。要点：
//! - 价格与服务端算的应付金额（含几分钱偏移）是唯一真相；客户端只传套餐与周期；
//! - 偏移池 1..=99 分随机取值，永不为 0、也不落在整数元上：用户按整数金额付款不会命中任何订单，
//!   只能进待认领人工核对，避免误付恰好撞上他人的待支付订单；
//! - 查账只认支付宝网关里 `direction == "收入"` 的那一腿（同一笔业务有 `_101/_102` 两腿，
//!   收入 + 支出，只取收入），并用 `(channel, trade_no)` 唯一约束防重复结算；
//! - 订单 10 分钟过期，过期后不再匹配；过期后到账、金额不符、重复付款进待认领流水。

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use rand::Rng;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::pkcs8::{DecodePublicKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool};

use crate::membership::Tier;
use crate::models::TenantId;

pub const CHANNEL_ALIPAY: &str = "alipay_bill";
/// 当前价格表版本（方案 §3.3）：调价时递增并在新订单上锁定，历史订单保留购买时版本。
pub const PRICE_VERSION: &str = "v1";
pub const ORDER_TTL_SECS: i64 = 10 * 60;
/// 已打开待匹配订单的查询起点向前多看的秒数（下单与到账可能有几秒差）。
pub const MATCH_LOOKBACK_SECS: i64 = 30;
/// 应付金额偏移池上界（分）：偏移取 1..=99，永不为 0，也不允许凑成整数元。
pub const MAX_OFFSET_CENTS: i64 = 99;
/// 同一租户 24 小时内最多创建多少笔订单（含过期/取消，防批量铺单）。
pub const DAILY_ORDER_LIMIT: i64 = 10;
/// 每日下单上限的滚动窗口（秒）。
pub const DAILY_ORDER_WINDOW_SECS: i64 = 86_400;
/// 订单过期后仍允许被自动匹配核对的宽限秒数（P0-4）：只补「付款时间在有效期内、但账单延迟
/// 或查账晚到了」的情况；付款时间晚于 `expires_at` 的仍不自动开通。
pub const MATCH_EXPIRED_GRACE_SECS: i64 = 900;
/// 应付金额冷却（秒，P0-2）：订单过期或取消后，其应付金额在有效期末（或取消时刻所在有效期）之后
/// 还要继续占用这么久，避免旧单迟到的付款命中新创建订单复用的同一金额。
pub const AMOUNT_COOLDOWN_SECS: i64 = 60;
/// 延迟匹配最大回溯（秒，P3-2）：只要到账时间落在订单/补差有效期内，最多回溯 7 天仍可自动结算；
/// 账单晚到、夜间停机、日终补查都走同一规则。
pub const LATE_MATCH_MAX_AGE_SECS: i64 = 7 * 86_400;
/// 后台查账活跃窗口（秒，P3-2）：最近 24 小时有下单/到账/部分付款时持续每 30 秒查账，
/// 以便及时发现重复付款；超过后交给日终对账与 7 天回溯匹配。
pub const ACTIVITY_WINDOW_SECS: i64 = 24 * 3600;
/// 误付认领窗口（秒，P3-3）：自到账时间（或订单过期时间）起 7 天内可认领；不再从下单时刻一刀切 60 分钟。
pub const CLAIM_WINDOW_SECS: i64 = 7 * 86_400;
/// 单个订单最多允许认领的次数（P1）：限制拆单刷认领。
pub const MAX_CLAIMS_PER_ORDER: i64 = 3;
/// 补差报价有效期（秒，P3-4）：保持 24 小时，过期后可刷新（直到部分付款截止时间）。
pub const TOPUP_TTL_SECS: i64 = 24 * 3600;
/// 部分付款自动关闭时长（秒，P3-4）：自首次认领成为 partial 起 72 小时未补齐，自动关闭并生成待退款任务。
pub const PARTIAL_CLOSE_SECS: i64 = 72 * 3600;
/// 支付宝账务明细单次查询最大跨度 31 天。
pub const MAX_QUERY_DAYS: i64 = 31;
/// 查账匹配允许的收款流水类型白名单（逗号分隔）；未配置或为空时不过滤（保持旧行为）。
/// 用真实账单抽样确认收款码收款对应的 `type` 取值后，再配置为对应值。
pub const MATCH_TYPES_ENV: &str = "TIMERBOX_ALIPAY_MATCH_TYPES";

/// 解析白名单环境变量：逗号分隔、去空白、忽略空项。
pub fn match_type_whitelist_from(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 判断一条收入流水的 `type` 是否在白名单内；白名单为空时一律放行。
pub fn match_type_allowed(type_tag: &str, whitelist: &[String]) -> bool {
    whitelist.is_empty() || whitelist.iter().any(|t| t == type_tag.trim())
}

fn match_type_whitelist() -> Vec<String> {
    std::env::var(MATCH_TYPES_ENV)
        .map(|v| match_type_whitelist_from(&v))
        .unwrap_or_default()
}

// ---------- 价格表 ----------

/// 周期折扣与价格版本（方案 §3.3）：月/季/半年/年 分别 1 / 0.95 / 0.9 / 0.8。金额按分四舍五入。
pub fn period_price_cents(tier: Tier, months: i64) -> Option<i64> {
    let base = tier.monthly_price_cents();
    if base == 0 {
        return None;
    }
    let total = match months {
        1 => base,
        3 => (base * 3 * 95 + 50) / 100,
        6 => (base * 6 * 90 + 50) / 100,
        12 => (base * 12 * 80 + 50) / 100,
        _ => return None,
    };
    Some(total)
}

/// 首购特价（仅首单月付，方案 §3.4）。
pub fn first_purchase_cents(tier: Tier) -> Option<i64> {
    match tier {
        Tier::Starter => Some(99),
        Tier::Plus => Some(190),
        Tier::Pro => Some(390),
        Tier::Max => Some(690),
        _ => None,
    }
}

/// 自然月顺延，月末截断（方案 §5.2）：1/31 + 1 月 = 2/28（闰年 2/29）。
pub fn add_months(ts: i64, months: i64) -> i64 {
    let Some(base) = Utc.timestamp_opt(ts, 0).single() else {
        return ts;
    };
    let total = base.year() as i64 * 12 + i64::from(base.month0()) + months;
    let year = (total.div_euclid(12)) as i32;
    let month0 = total.rem_euclid(12) as u32;
    let last = last_day_of_month(year, month0 + 1);
    let day = base.day().min(last);
    let local = NaiveDate::from_ymd_opt(year, month0 + 1, day)
        .and_then(|d| d.and_hms_opt(base.hour(), base.minute(), base.second()))
        .and_then(|dt| Utc.from_local_datetime(&dt).single());
    local.map(|dt| dt.timestamp()).unwrap_or(ts)
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(28)
}

// ---------- 支付宝网关 ----------

/// 支付宝开放平台配置。私钥与支付宝公钥只放内存/配置文件，不写库、不进日志。
#[derive(Debug, Clone)]
pub struct AlipayConfig {
    pub app_id: String,
    /// 应用私钥（PKCS#8 或 PKCS#1 PEM，或单行 base64）
    app_private_pem: String,
    /// 支付宝公钥（单行 base64 或 PEM），用于响应验签
    alipay_public_pem: String,
    /// 网关地址；测试可指向 mock
    pub gateway: String,
}

impl AlipayConfig {
    /// 从环境变量构造：`TIMERBOX_ALIPAY_APP_ID` / `TIMERBOX_ALIPAY_APP_PRIVATE_KEY`（文件路径或内容）
    /// / `TIMERBOX_ALIPAY_PUBLIC_KEY`（同上）/ `TIMERBOX_ALIPAY_GATEWAY`（可选）。
    pub fn from_env() -> Result<Option<Self>> {
        let app_id = std::env::var("TIMERBOX_ALIPAY_APP_ID")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let Some(app_id) = app_id else {
            return Ok(None);
        };
        let private = std::env::var("TIMERBOX_ALIPAY_APP_PRIVATE_KEY")
            .context("缺 TIMERBOX_ALIPAY_APP_PRIVATE_KEY")?;
        let public =
            std::env::var("TIMERBOX_ALIPAY_PUBLIC_KEY").context("缺 TIMERBOX_ALIPAY_PUBLIC_KEY")?;
        let gateway = std::env::var("TIMERBOX_ALIPAY_GATEWAY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://openapi.alipay.com/gateway.do".into());
        Ok(Some(Self {
            app_id,
            app_private_pem: read_key(&private)?,
            alipay_public_pem: read_key(&public)?,
            gateway,
        }))
    }

    /// 校验配置能否解析出可用的 RSA 密钥（避免上线后才在第一次查账时才发现格式错）。
    pub fn validate(&self) -> Result<()> {
        let _ = self.private_key()?;
        let _ = self.public_key()?;
        Ok(())
    }

    fn private_key(&self) -> Result<RsaPrivateKey> {
        let pem = normalize_pem(&self.app_private_pem, "PRIVATE KEY");
        RsaPrivateKey::from_pkcs8_pem(&pem)
            .or_else(|_| {
                let pkcs1 = normalize_pem(&self.app_private_pem, "RSA PRIVATE KEY");
                RsaPrivateKey::from_pkcs1_pem(&pkcs1)
            })
            .map_err(|e| anyhow::anyhow!("应用私钥无法解析：{e}"))
    }

    fn public_key(&self) -> Result<RsaPublicKey> {
        let pem = normalize_pem(&self.alipay_public_pem, "PUBLIC KEY");
        RsaPublicKey::from_public_key_pem(&pem)
            .map_err(|e| anyhow::anyhow!("支付宝公钥无法解析：{e}"))
    }
}

fn read_key(raw: &str) -> Result<String> {
    let raw = raw.trim();
    if raw.contains("-----BEGIN") {
        return Ok(raw.to_string());
    }
    let p = std::path::Path::new(raw);
    if p.exists() {
        return std::fs::read_to_string(p)
            .with_context(|| format!("读取密钥文件失败：{}", p.display()));
    }
    Ok(raw.to_string())
}

/// 把单行 base64 或裸私钥包成 PEM。`.replace('\n', "")` 也清掉 Windows 的 `\r`。
fn normalize_pem(raw: &str, label: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains("-----BEGIN") {
        return trimmed.to_string();
    }
    let body: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct BillTxn {
    pub account_log_id: String,
    pub alipay_order_no: String,
    #[serde(default)]
    pub merchant_order_no: String,
    /// 收入/支出
    pub direction: String,
    /// 带两位小数的原字符串，转分用 `yuan_to_cents`
    pub trans_amount: String,
    pub trans_dt: String,
    #[serde(default)]
    pub other_account: String,
    #[serde(default, rename = "type")]
    pub type_tag: String,
}

/// 把 `"0.93"` / `"12.00"` 这类元金额串转成整数分；非法返回 None。
pub fn yuan_to_cents(s: &str) -> Option<i64> {
    let s = s.trim();
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (whole, frac) = body.split_once('.').unwrap_or((body, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let mut frac2 = frac.chars().take(2).collect::<String>();
    while frac2.len() < 2 {
        frac2.push('0');
    }
    let frac: i64 = if frac2.is_empty() {
        0
    } else {
        frac2.parse().ok()?
    };
    let cents = whole.checked_mul(100)?.checked_add(frac)?;
    Some(if neg { -cents } else { cents })
}

/// `alipay.data.bill.accountlog.query` 的 `biz_content` 组装与请求签名。
pub fn signed_params(
    cfg: &AlipayConfig,
    method: &str,
    biz: &Value,
    now: &str,
) -> Result<Vec<(String, String)>> {
    let biz = serde_json::to_string(biz)?;
    let mut params: Vec<(String, String)> = vec![
        ("app_id".into(), cfg.app_id.clone()),
        ("method".into(), method.into()),
        ("format".into(), "json".into()),
        ("charset".into(), "UTF-8".into()),
        ("sign_type".into(), "RSA2".into()),
        ("timestamp".into(), now.into()),
        ("version".into(), "1.0".into()),
        ("biz_content".into(), biz),
    ];
    // 待签名串：按参数名升序，包含 sign_type；不含 sign。
    let mut sorted = params.clone();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let to_sign = sorted
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let key = cfg.private_key()?;
    let padding = Pkcs1v15Sign::new::<sha2::Sha256>();
    let digest = <sha2::Sha256 as sha2::Digest>::digest(to_sign.as_bytes());
    let sig = key
        .sign(padding, &digest)
        .map_err(|e| anyhow::anyhow!("签名失败：{e}"))?;
    params.push(("sign".into(), base64_encode(&sig)));
    Ok(params)
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn base64_decode(s: &str) -> Result<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .context("base64 解码失败")
}

/// 验签：支付宝网关签的是 `xxx_response` **值对象** 的原始 JSON（不含外层 key，保留原序）。
/// 我们按网关返回原文里定位该值对象的起止位置截取原文（而不是重新序列化）。
pub fn verify_response(cfg: &AlipayConfig, body: &str, response_key: &str) -> Result<bool> {
    let value: Value = serde_json::from_str(body).context("网关返回不是合法 JSON")?;
    let sign = match value.get("sign").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => s,
        _ => return Ok(false),
    };
    let Some(frag) = extract_response_object(body, response_key) else {
        return Ok(false);
    };
    let pub_key = cfg.public_key()?;
    let sig = base64_decode(sign)?;
    let verifier = rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(pub_key);
    use rsa::signature::Verifier;
    let signature = rsa::pkcs1v15::Signature::try_from(sig.as_slice())
        .map_err(|_| anyhow::anyhow!("签名长度不对"))?;
    Ok(verifier.verify(frag.as_bytes(), &signature).is_ok())
}

/// 从网关原始 JSON 里截取 `"response_key"` 对应值对象的原文片段。
fn extract_response_object(body: &str, response_key: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        // 读一个完整的字符串字面量（处理反斜杠转义）：字符串内部的同名文字不是键
        let start = i + 1;
        let mut j = start;
        let mut escaped = false;
        while j < bytes.len() {
            match bytes[j] {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => break,
                _ => {}
            }
            j += 1;
        }
        if j >= bytes.len() {
            return None;
        }
        let raw = &body[start..j];
        i = j + 1;
        if raw != response_key {
            continue;
        }
        // 键后面必须跟冒号，说明这是对象里的键而不是别的字段值
        let mut k = i;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        if k >= bytes.len() || bytes[k] != b':' {
            continue;
        }
        k += 1;
        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
        }
        if k >= bytes.len() || bytes[k] != b'{' {
            return None;
        }
        let start = k;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        for (off, ch) in body[start..].char_indices() {
            if in_str {
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
                continue;
            }
            match ch {
                '"' => in_str = true,
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(body[start..start + off + 1].to_string());
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    None
}

/// 向支付宝网关请求账务明细（单次区间 ≤31 天，`page_size=200` 分页直到取完）。
pub async fn fetch_account_log(
    cfg: &AlipayConfig,
    http: &reqwest::Client,
    start: &str,
    end: &str,
) -> Result<(Vec<BillTxn>, i64)> {
    let mut all = Vec::new();
    let mut total = 0i64;
    for page in 1..=50 {
        let biz = json!({"start_time": start, "end_time": end, "page_no": page.to_string(), "page_size": "200"});
        let now = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let params = signed_params(cfg, "alipay.data.bill.accountlog.query", &biz, &now)?;
        let resp = http
            .get(&cfg.gateway)
            .query(&params)
            .send()
            .await
            .context("请求支付宝网关失败")?;
        let status = resp.status();
        let text = resp.text().await.context("读取支付宝响应失败")?;
        if !status.is_success() {
            bail!("支付宝网关返回 HTTP {status}");
        }
        let verified = verify_response(cfg, &text, "alipay_data_bill_accountlog_query_response")?;
        let value: Value = serde_json::from_str(&text).context("支付宝响应不是合法 JSON")?;
        let node = &value["alipay_data_bill_accountlog_query_response"];
        let code = node["code"].as_str().unwrap_or_default();
        if code != "10000" {
            let sub = node["sub_msg"]
                .as_str()
                .or_else(|| node["msg"].as_str())
                .unwrap_or("未知错误");
            bail!("支付宝查账失败（{code}）：{sub}");
        }
        if !verified {
            bail!("支付宝响应验签失败，拒绝采信");
        }
        // 支付宝开放平台把 `total_size` 序列化为字符串（如 "1"），也可能给数字，两种都兼容；
        // 解析不到时按 0 处理（不做完整性判定），不要因此误报“不完整”。
        let page_total = node["total_size"]
            .as_i64()
            .or_else(|| {
                node["total_size"]
                    .as_str()
                    .and_then(|s| s.trim().parse().ok())
            })
            .unwrap_or(0);
        if page == 1 {
            total = page_total;
        }
        let list = node["detail_list"].as_array().cloned().unwrap_or_default();
        if list.is_empty() {
            break;
        }
        for item in &list {
            let txn: BillTxn = serde_json::from_value(item.clone())
                .with_context(|| format!("账务明细字段不符合预期：{item}"))?;
            all.push(txn);
        }
        if all.len() as i64 >= total || list.len() < 200 {
            break;
        }
    }
    if total > 0 && all.len() as i64 != total {
        bail!(
            "账务明细不完整：取到 {} 条，账单共 {total} 条（可能超出分页上限），请稍后重试",
            all.len()
        );
    }
    Ok((all, total))
}

/// 费率/单据时间：`trans_dt` 是北京时间的 `YYYY-MM-DD HH:MM:SS`，转成 UTC 时间戳。
pub fn parse_trans_dt(s: &str) -> Option<i64> {
    let naive = NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    let tz = chrono_tz::Asia::Shanghai;
    tz.from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp())
}

// ---------- 订单 ----------

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct Order {
    pub order_no: String,
    pub tenant_id: i64,
    pub tier: String,
    pub months: i64,
    pub channel: String,
    pub list_price_cents: i64,
    pub pay_cents: i64,
    pub price_kind: String,
    /// 下单时的价格表版本（方案 §3.3）；历史数据为空串
    #[serde(default)]
    pub price_version: String,
    pub status: String,
    pub pay_trade_no: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub paid_at: Option<i64>,
    /// 已认领/已付累计金额（分，P1）；全额直接结算时等于实付金额
    #[serde(default)]
    pub paid_cents: i64,
    /// 当前待补差金额（分，P1）；仅 `partial` 状态有意义
    #[serde(default)]
    pub topup_cents: i64,
    #[serde(default)]
    pub topup_issued_at: Option<i64>,
    #[serde(default)]
    pub topup_expires_at: Option<i64>,
    /// 多付金额（分，P1）：实付超过订单应付的部分，不超过 99 分才会自动结算
    #[serde(default)]
    pub overpay_cents: i64,
    /// 已认领次数（P1）
    #[serde(default)]
    pub claim_count: i64,
    /// 部分付款截止时间（P3-4）：到期未补齐自动关闭并转入待退款任务
    #[serde(default)]
    pub partial_deadline: Option<i64>,
    /// 订单关闭时间（P3-2）
    #[serde(default)]
    pub closed_at: Option<i64>,
}

/// 订单表的完整列清单（含 P1/P3 新增列），所有 `query_as::<_, Order>` 共用，避免漏列。
pub(crate) const ORDER_COLUMNS: &str = "order_no, tenant_id, tier, months, channel, list_price_cents, \
     pay_cents, price_kind, price_version, status, pay_trade_no, created_at, expires_at, paid_at, \
     paid_cents, topup_cents, topup_issued_at, topup_expires_at, overpay_cents, claim_count, \
     partial_deadline, closed_at";

fn order_no() -> String {
    format!("TB{}", crate::auth::random_token(12).to_uppercase())
}

/// 管理员补开订单用的订单号（与普通订单同格式，便于用户侧识别与查询）。
pub fn reopen_order_no() -> String {
    order_no()
}

/// 当前被占用的应付金额（分）：未关闭的 pending 单，加上过期/取消但仍在冷却窗口
/// （`expires_at > now - AMOUNT_COOLDOWN_SECS`）内的订单，避免复用旧金额造成迟到付款误撞。
pub async fn taken_pay_cents(conn: &mut SqliteConnection, now: i64) -> Result<Vec<i64>> {
    // 应付金额 + 未过期的补差金额（P1）：两类唯一金额互不撞车，统一在同一集合里分配。
    let cutoff = now - AMOUNT_COOLDOWN_SECS;
    let rows = sqlx::query_scalar(
        "SELECT pay_cents FROM billing_orders \
         WHERE status IN ('pending','expired','cancelled') AND expires_at > ? \
         UNION \
         SELECT topup_cents FROM billing_orders \
         WHERE status = 'partial' AND topup_cents > 0 AND topup_expires_at IS NOT NULL \
           AND topup_expires_at > ?",
    )
    .bind(cutoff)
    .bind(cutoff)
    .fetch_all(conn)
    .await?;
    Ok(rows)
}

/// 任意周期支付成功都会用掉首购资格；未结清的补差退款不算购买。
/// 保留首购订单原有的占位语义，取消或过期时由关单逻辑释放。
pub(crate) async fn first_purchase_used(
    conn: &mut SqliteConnection,
    tenant: TenantId,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM billing_orders WHERE tenant_id = ? AND (\
           (price_kind = 'first' AND first_purchase = 1) OR status = 'paid' OR \
           (status = 'refunded' AND close_reason <> 'partial_closed')))",
    )
    .bind(tenant.0)
    .fetch_one(conn)
    .await?)
}

/// 创建订单：服务端算价 + 在未关闭订单窗口里挑一个不撞车的唯一应付金额（含几分钱偏移）。
pub async fn create_order(
    pool: &SqlitePool,
    tenant: TenantId,
    tier: Tier,
    months: i64,
    idem_key: &str,
    now: i64,
) -> Result<Order> {
    let base = period_price_cents(tier, months)
        .ok_or_else(|| anyhow::anyhow!("该套餐不支持购买或不支持这个周期"))?;
    if !matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) {
        bail!("该套餐不支持购买");
    }
    if idem_key.trim().is_empty() {
        bail!("缺少幂等键");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // 幂等：同一租户同 key 直接返回旧单
    if let Some(old) = sqlx::query_as::<_, Order>(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE tenant_id = ? AND idem_key = ?"
    ))
    .bind(tenant.0)
    .bind(idem_key)
    .fetch_optional(&mut *tx)
    .await?
    {
        tx.commit().await?;
        return Ok(old);
    }
    // 防铺单（P0-1）：
    // - 每租户 24 小时内最多创建 DAILY_ORDER_LIMIT 笔订单（含过期/取消，防批量脚本刷单占坑）；
    // - 同一租户同时只保留 1 笔待支付订单：新单创建时把旧 pending 单关掉并释放其首购资格，
    //   避免一个账号连续下多单把同一档位的偏移金额全部占满（旧单迟到付款仍按金额冷却防误撞）。
    // 存在未关闭的部分付款订单时禁止再下新单（P3-4）：避免同时挂一笔待补差和一笔待支付造成重复付款
    if let Some(partial_no) = sqlx::query_scalar::<_, String>(
        "SELECT order_no FROM billing_orders WHERE tenant_id = ? AND status = 'partial' \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant.0)
    .fetch_optional(&mut *tx)
    .await?
    {
        tx.rollback().await?;
        bail!("您有一笔待补差的订单（{partial_no}），请先完成补差后再下单");
    }
    let recent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND created_at > ?",
    )
    .bind(tenant.0)
    .bind(now - DAILY_ORDER_WINDOW_SECS)
    .fetch_one(&mut *tx)
    .await?;
    if recent >= DAILY_ORDER_LIMIT {
        bail!("今日下单次数已达上限，请稍后再试或联系管理员");
    }
    sqlx::query(
        "UPDATE billing_orders SET status = 'cancelled', closed_at = ?, close_reason = 'superseded', \
         first_purchase = CASE WHEN price_kind = 'first' THEN 0 ELSE first_purchase END \
         WHERE tenant_id = ? AND status = 'pending'",
    )
    .bind(now)
    .bind(tenant.0)
    .execute(&mut *tx)
    .await?;
    // 首购特价：仅首单月付；用了首购资格（含退款单）就不恢复
    let used_first = first_purchase_used(&mut tx, tenant).await?;
    let price_kind = if !used_first && months == 1 && first_purchase_cents(tier).is_some() {
        "first"
    } else {
        "regular"
    };
    let list = if price_kind == "first" {
        first_purchase_cents(tier).unwrap()
    } else {
        base
    };
    // 未关闭订单（pending 且未过期）的应付金额不能撞车。偏移池 1..=99 分：
    // - 不用 0：用户按整数牌价（如 6.90）付款时不会命中任何订单，只能进待认领；
    // - 跳过凑成整数元的偏移（如 690 + 10 = 700）：用户按 7.00 这类整数金额付款也不会误撞；
    // - 从随机起点挑空位，避免各价格档的应付金额长期集中在固定几个值上；
    // - 金额冷却（P0-2）：已过期/已取消订单在冷却窗口内仍占用原应付金额。
    let taken = taken_pay_cents(&mut tx, now).await?;
    let start = rand::thread_rng().gen_range(1..=MAX_OFFSET_CENTS);
    let mut offset = None;
    for k in 0..MAX_OFFSET_CENTS {
        let o = (start - 1 + k) % MAX_OFFSET_CENTS + 1;
        let candidate = list + o;
        if candidate % 100 != 0 && !taken.contains(&candidate) {
            offset = Some(o);
            break;
        }
    }
    let Some(offset) = offset else {
        bail!("当前待支付订单过多，请稍后再试");
    };
    let pay = list + offset;
    let no = order_no();
    sqlx::query(
        "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, \
         pay_cents, price_kind, first_purchase, status, idem_key, created_at, expires_at, price_version) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?, ?)",
    )
    .bind(&no)
    .bind(tenant.0)
    .bind(tier.as_str())
    .bind(months)
    .bind(CHANNEL_ALIPAY)
    .bind(list)
    .bind(pay)
    .bind(price_kind)
    .bind(i64::from(price_kind == "first"))
    .bind(idem_key)
    .bind(now)
    .bind(now + ORDER_TTL_SECS)
    .bind(PRICE_VERSION)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Order {
        order_no: no,
        tenant_id: tenant.0,
        tier: tier.as_str().to_string(),
        months,
        channel: CHANNEL_ALIPAY.into(),
        list_price_cents: list,
        pay_cents: pay,
        price_kind: price_kind.into(),
        price_version: PRICE_VERSION.into(),
        status: "pending".into(),
        pay_trade_no: String::new(),
        created_at: now,
        expires_at: now + ORDER_TTL_SECS,
        paid_at: None,
        paid_cents: 0,
        topup_cents: 0,
        topup_issued_at: None,
        topup_expires_at: None,
        overpay_cents: 0,
        claim_count: 0,
        partial_deadline: None,
        closed_at: None,
    })
}

/// 把过期仍未支付的订单关闭（待认领由查账侧处理）。返回关闭条数。
pub async fn expire_orders(pool: &SqlitePool, now: i64) -> Result<u64> {
    // 过期未支付的订单不再占用首购资格：只有真正结算过（paid/refunded）的首购单才算用掉。
    let n = sqlx::query(
        "UPDATE billing_orders SET status = 'expired', closed_at = ?, close_reason = 'expired', \
         first_purchase = CASE WHEN price_kind = 'first' THEN 0 ELSE first_purchase END \
         WHERE status = 'pending' AND expires_at <= ?",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n)
}

/// 查账匹配结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchOutcome {
    /// 命中并结算了订单
    Paid(String),
    /// 未匹配，进了待认领
    Unmatched(String),
    /// 同一交易号已处理过（重复拉取），跳过
    Duplicate,
    /// 非收入方向（支出腿），忽略
    Ignored,
}

/// 处理一条账务流水：重复判定 → 收入方向过滤 → 找未关闭且金额精确相等的订单 → 事务内结算。
///
/// 同一事务里：标记订单 paid、写 payment_events、结算订阅（含首购资格）、写 membership_events。
pub async fn process_transaction(
    pool: &SqlitePool,
    txn: &BillTxn,
    now: i64,
) -> Result<MatchOutcome> {
    process_transaction_with(pool, txn, now, &match_type_whitelist()).await
}

/// 同 [`process_transaction`]，但由调用方显式传入收款类型白名单（测试或离线对账使用）。
pub async fn process_transaction_with(
    pool: &SqlitePool,
    txn: &BillTxn,
    now: i64,
    type_whitelist: &[String],
) -> Result<MatchOutcome> {
    // 只认收入方向；支出腿（同单另一条）直接跳过，不写事件（去重靠交易号唯一）。
    if txn.direction != "收入" {
        return Ok(MatchOutcome::Ignored);
    }
    let Some(cents) = yuan_to_cents(&txn.trans_amount) else {
        return Ok(MatchOutcome::Ignored);
    };
    if cents <= 0 {
        return Ok(MatchOutcome::Ignored);
    }
    let Some(paid_at) = parse_trans_dt(&txn.trans_dt) else {
        bail!("流水时间无法解析：{}", txn.trans_dt);
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // 交易号去重：已经处理过（无论结果）就跳过
    let seen: Option<(String,)> =
        sqlx::query_as("SELECT outcome FROM payment_events WHERE channel = ? AND trade_no = ?")
            .bind(CHANNEL_ALIPAY)
            .bind(&txn.alipay_order_no)
            .fetch_optional(&mut *tx)
            .await?;
    if seen.is_some() {
        tx.commit().await?;
        return Ok(MatchOutcome::Duplicate);
    }
    // 收款类型白名单（P0-3）：非收款码收入（转账、红包回冲等）不参与自动匹配，只进待认领
    if !match_type_allowed(&txn.type_tag, type_whitelist) {
        record_unmatched(&mut tx, txn, cents, "non_qr_income", now).await?;
        tx.commit().await?;
        return Ok(MatchOutcome::Unmatched(txn.alipay_order_no.clone()));
    }
    // 匹配只看「到账时间是否在有效期内」（P3-2），`now` 只用于限制最大回溯 7 天。
    let min_paid_at = now - LATE_MATCH_MAX_AGE_SECS;
    // 补差匹配（P1/P3-2）：`partial` 订单按唯一补差金额命中，且到账时间必须落在报价有效期内。
    // 付款账号：空值降级为「唯一金额 + 到账时间窗」自动结算；认领与补差账号都非空且不一致才转人工。
    let topups: Vec<Order> = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders \
         WHERE status = 'partial' AND topup_cents = ? \
           AND topup_issued_at IS NOT NULL AND topup_expires_at IS NOT NULL \
           AND topup_issued_at <= ? + ? AND topup_expires_at >= ? AND ? >= ? \
         ORDER BY created_at ASC"
    ))
    .bind(cents)
    .bind(paid_at)
    .bind(MATCH_LOOKBACK_SECS)
    .bind(paid_at)
    .bind(paid_at)
    .bind(min_paid_at)
    .fetch_all(&mut *tx)
    .await?;
    let outcome = if topups.len() == 1 {
        let order = &topups[0];
        if claim_payer_matches(&mut tx, &order.order_no, &txn.other_account).await? {
            settle_topup_order(
                &mut tx,
                order,
                &txn.alipay_order_no,
                cents,
                &txn.other_account,
                paid_at,
            )
            .await?;
            sqlx::query(
                "INSERT INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, order_no, created_at) \
                 VALUES (?, ?, ?, ?, 'matched', ?, ?)",
            )
            .bind(CHANNEL_ALIPAY)
            .bind(&txn.alipay_order_no)
            .bind(cents)
            .bind(&txn.trans_dt)
            .bind(&order.order_no)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            MatchOutcome::Paid(order.order_no.clone())
        } else {
            record_unmatched(&mut tx, txn, cents, "payer_mismatch", now).await?;
            MatchOutcome::Unmatched(txn.alipay_order_no.clone())
        }
    } else if topups.len() > 1 {
        record_unmatched(&mut tx, txn, cents, "ambiguous", now).await?;
        MatchOutcome::Unmatched(txn.alipay_order_no.clone())
    } else {
        // 普通订单匹配（P3-2）：pending / expired / cancelled 都按到账时间是否在有效期内判定；
        // 金额对上了补差报价但到账时间不在报价期内时，会落到这里继续匹配新订单（修复 B5 短路）。
        let candidates: Vec<Order> = sqlx::query_as(&format!(
            "SELECT {ORDER_COLUMNS} FROM billing_orders \
             WHERE status IN ('pending','expired','cancelled') AND pay_cents = ? \
               AND created_at <= ? + ? AND ? <= expires_at AND expires_at >= ? \
             ORDER BY created_at ASC"
        ))
        .bind(cents)
        .bind(paid_at)
        .bind(MATCH_LOOKBACK_SECS)
        .bind(paid_at)
        .bind(min_paid_at)
        .fetch_all(&mut *tx)
        .await?;
        if candidates.len() == 1 {
            let order = &candidates[0];
            if paid_at >= order.created_at - MATCH_LOOKBACK_SECS
                && paid_at <= order.expires_at
                && order.pay_cents == cents
            {
                settle_paid_order(&mut tx, order, &txn.alipay_order_no, paid_at, now).await?;
                sqlx::query(
                    "INSERT INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, order_no, created_at) \
                     VALUES (?, ?, ?, ?, 'matched', ?, ?)",
                )
                .bind(CHANNEL_ALIPAY)
                .bind(&txn.alipay_order_no)
                .bind(cents)
                .bind(&txn.trans_dt)
                .bind(&order.order_no)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                MatchOutcome::Paid(order.order_no.clone())
            } else {
                record_unmatched(&mut tx, txn, cents, "amount_mismatch", now).await?;
                MatchOutcome::Unmatched(txn.alipay_order_no.clone())
            }
        } else if candidates.len() > 1 {
            // 金额冲突（理论上不同时窗不撞车；若发生不强行分配，转人工）
            record_unmatched(&mut tx, txn, cents, "ambiguous", now).await?;
            MatchOutcome::Unmatched(txn.alipay_order_no.clone())
        } else {
            // 没有匹配订单：过期后到账/金额不符/重复付款/未知
            let reason = classify_unmatched(&mut tx, cents, paid_at).await?;
            record_unmatched(&mut tx, txn, cents, reason, now).await?;
            MatchOutcome::Unmatched(txn.alipay_order_no.clone())
        }
    };
    tx.commit().await?;
    if let MatchOutcome::Paid(order_no) = &outcome {
        // 站内通知：开通成功。写入失败不影响已完成的结算（通知有 dedup，可安全重试）。
        if let Err(e) = crate::membership_notify::order_paid(pool, order_no).await {
            tracing::warn!("写入订单到账通知失败 {order_no}: {e:#}");
        }
        // 续费/购买恢复后解除到期降级暂停（幂等）
        if let Some(tenant_id) = order_tenant(pool, order_no).await
            && let Err(e) = crate::membership_downgrade::resume_if_covered(
                pool,
                crate::models::TenantId(tenant_id),
                now,
            )
            .await
        {
            tracing::warn!("订单到账后恢复暂停任务失败 {order_no}: {e:#}");
        }
    }
    Ok(outcome)
}

async fn classify_unmatched(
    tx: &mut SqliteConnection,
    cents: i64,
    paid_at: i64,
) -> Result<&'static str> {
    // 重复付款：同金额的已支付订单（金额唯一性使同额流水多半是重复支付）
    let duplicate: Option<(String,)> = sqlx::query_as(
        "SELECT order_no FROM billing_orders WHERE status = 'paid' AND pay_cents = ? \
         AND created_at <= ? + ? ORDER BY created_at DESC LIMIT 1",
    )
    .bind(cents)
    .bind(paid_at)
    .bind(MATCH_LOOKBACK_SECS)
    .fetch_optional(&mut *tx)
    .await?;
    if duplicate.is_some() {
        return Ok("duplicate");
    }
    let expired: Option<(String,)> = sqlx::query_as(
        "SELECT order_no FROM billing_orders WHERE status IN ('expired','cancelled') AND pay_cents = ? \
         AND created_at <= ? + ? ORDER BY created_at DESC LIMIT 1",
    )
    .bind(cents)
    .bind(paid_at)
    .bind(MATCH_LOOKBACK_SECS)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(if expired.is_some() {
        "expired"
    } else {
        "amount_mismatch"
    })
}

async fn record_unmatched(
    tx: &mut SqliteConnection,
    txn: &BillTxn,
    cents: i64,
    reason: &str,
    now: i64,
) -> Result<()> {
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, other_account, type_tag, merchant_order_no, reason, status, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
    )
    .bind(CHANNEL_ALIPAY)
    .bind(&txn.alipay_order_no)
    .bind(cents)
    .bind(&txn.trans_dt)
    .bind(&txn.other_account)
    .bind(&txn.type_tag)
    .bind(&txn.merchant_order_no)
    .bind(reason)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted > 0 {
        sqlx::query(
            "INSERT INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, created_at) \
             VALUES (?, ?, ?, ?, 'unmatched', ?)",
        )
        .bind(CHANNEL_ALIPAY)
        .bind(&txn.alipay_order_no)
        .bind(cents)
        .bind(&txn.trans_dt)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// 订单结算：同一个事务里标记订单 paid、写订阅、写权益流水。
/// 调用方已确保订单是 pending 且未被其他交易占用。
async fn settle_paid_order(
    tx: &mut SqliteConnection,
    order: &Order,
    trade_no: &str,
    paid_at: i64,
    now: i64,
) -> Result<()> {
    let changed = sqlx::query(
        "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ?, \
         paid_cents = pay_cents, overpay_cents = 0, topup_cents = 0, \
         topup_issued_at = NULL, topup_expires_at = NULL, \
         first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
         WHERE order_no = ? AND status IN ('pending','expired','cancelled')",
    )
    .bind(paid_at)
    .bind(trade_no)
    .bind(&order.order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("订单 {} 状态已变更，无法结算", order.order_no);
    }
    // 购买订阅从到账时刻起算（不是处理时刻）；`now` 只用于判断已有订阅是否仍有效。
    // 到期前 7 天内续费在这里一并发放 15 天回馈（见 `grant_order_purchase`）。
    let _ = now;
    grant_order_purchase(tx, order, paid_at, paid_at).await?;
    Ok(())
}

/// 补差自动结算前的付款账号一致性检查（P1/P3-2）：
/// 空值降级为「唯一金额 + 到账时间窗」自动结算；只有认领与补差账号都非空且不一致才返回 false。
async fn claim_payer_matches(
    tx: &mut SqliteConnection,
    order_no: &str,
    payer_account: &str,
) -> Result<bool> {
    let payer = payer_account.trim();
    let accounts: Vec<String> = sqlx::query_scalar(
        "SELECT payer_account FROM billing_order_payments \
         WHERE order_no = ? AND kind = 'claim' AND released_at IS NULL",
    )
    .bind(order_no)
    .fetch_all(&mut *tx)
    .await?;
    let nonempty: Vec<&String> = accounts.iter().filter(|a| !a.trim().is_empty()).collect();
    if payer.is_empty() || nonempty.is_empty() {
        return Ok(true);
    }
    Ok(nonempty.iter().all(|a| a.trim() == payer))
}

/// 补差到账结算（P1）：累计已付、记多付金额、写补差流水、发放权益。
async fn settle_topup_order(
    tx: &mut SqliteConnection,
    order: &Order,
    trade_no: &str,
    amount_cents: i64,
    payer_account: &str,
    paid_at: i64,
) -> Result<()> {
    let paid_total = order.paid_cents + amount_cents;
    let overpay = (paid_total - order.pay_cents).max(0);
    let changed = sqlx::query(
        "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ?, \
         paid_cents = ?, overpay_cents = ?, topup_cents = 0, \
         topup_issued_at = NULL, topup_expires_at = NULL, \
         first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
         WHERE order_no = ? AND status = 'partial'",
    )
    .bind(paid_at)
    .bind(trade_no)
    .bind(paid_total)
    .bind(overpay)
    .bind(&order.order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("订单 {} 状态已变更，无法结算", order.order_no);
    }
    sqlx::query(
        "INSERT INTO billing_order_payments \
         (order_no, trade_no, amount_cents, kind, payer_account, paid_at, created_at) \
         VALUES (?, ?, ?, 'topup', ?, ?, ?)",
    )
    .bind(&order.order_no)
    .bind(trade_no)
    .bind(amount_cents)
    .bind(payer_account)
    .bind(paid_at)
    .bind(paid_at)
    .execute(&mut *tx)
    .await?;
    // 认领时该流水在 payment_events 里仍是 unmatched（B13）：订单结算后同步置为 matched
    sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND outcome IN ('unmatched','claimed') \
           AND trade_no IN (SELECT trade_no FROM billing_order_payments WHERE order_no = ? AND kind = 'claim')",
    )
    .bind(&order.order_no)
    .bind(CHANNEL_ALIPAY)
    .bind(&order.order_no)
    .execute(&mut *tx)
    .await?;
    grant_order_purchase(tx, order, paid_at, paid_at).await?;
    Ok(())
}

/// 订单可退金额（分）：按实付计算（认领/补差累计的 `paid_cents`，含多付；旧数据回退到 `pay_cents`）。
pub fn refundable_cents(order: &Order) -> i64 {
    order.paid_cents.max(order.pay_cents)
}

/// 统一撤销某订单发放的会员权益（P3-5）：
/// 1. 取消该订单产生的 `purchase` 与续费回馈 `renewal` 订阅；
/// 2. 剩余有效订阅按原起始顺序、从 `now` 起首尾相接重排，保留各自时长
///    （而不是按秒数从尾部硬扣，避免 31 天月 / 28 天月等自然月长度差异导致多扣或清空），
///    保证叠加订阅下的总到期时间准确、不留空档。
///
/// 返回被撤销的总秒数。调用方负责写 `membership_events` 与业务状态。
pub(crate) async fn revoke_order_entitlement(
    tx: &mut SqliteConnection,
    order: &Order,
    now: i64,
) -> Result<i64> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT id, starts_at, ends_at FROM subscriptions \
         WHERE tenant_id = ? AND status IN ('active', 'suspended') \
           AND ((source = 'purchase' AND source_ref = ?) OR (source = 'renewal' AND source_ref = ?))",
    )
    .bind(order.tenant_id)
    .bind(&order.order_no)
    .bind(format!("renewal:{}", order.order_no))
    .fetch_all(&mut *tx)
    .await?;
    let mut cut_secs = 0_i64;
    for (id, start, end) in &rows {
        cut_secs += (*end - *start).max(0);
        sqlx::query(
            "UPDATE subscriptions SET status = 'cancelled', cancelled_at = ?, \
             suspended_by_admin = 0, suspended_at = 0, suspend_note = '' WHERE id = ?",
        )
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    if cut_secs == 0 {
        return Ok(0);
    }
    reflow_after_revocation(tx, TenantId(order.tenant_id), now).await?;
    Ok(cut_secs)
}

/// 撤销不能留下空档，也不能把暂停期间撤销的时长留给恢复后的队列。
pub(crate) async fn reflow_after_revocation(
    tx: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<()> {
    let others: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT id, starts_at, ends_at FROM subscriptions \
         WHERE tenant_id = ? AND (status = 'active' OR (status = 'suspended' AND suspended_by_admin = 1)) \
           AND tier IN ('starter','plus','pro','max') AND ends_at > ? \
         ORDER BY CASE WHEN status = 'active' THEN 0 ELSE 1 END, starts_at ASC, id ASC",
    )
    .bind(tenant.0)
    .bind(now)
    .fetch_all(&mut *tx)
    .await?;
    let mut cursor = now;
    for (id, start, end) in others {
        let dur = (end - start.max(now)).max(0);
        if dur == 0 {
            sqlx::query(
                "UPDATE subscriptions SET status = 'cancelled', cancelled_at = ? WHERE id = ?",
            )
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            continue;
        }
        let new_end = cursor + dur;
        sqlx::query("UPDATE subscriptions SET starts_at = ?, ends_at = ? WHERE id = ?")
            .bind(cursor)
            .bind(new_end)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        cursor = new_end;
    }
    crate::membership_downgrade::reconcile_tasks_in(tx, tenant, now).await
}

/// 发放订阅的参数。
async fn order_tenant(pool: &SqlitePool, order_no: &str) -> Option<i64> {
    sqlx::query_scalar("SELECT tenant_id FROM billing_orders WHERE order_no = ?")
        .bind(order_no)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

pub struct GrantSpec<'a> {
    pub tenant_id: i64,
    pub tier: Tier,
    /// purchase | grant | code | referral | compensation | legacy
    pub source: &'a str,
    /// 来源单号 / 批次号 / 兑换码摘要 / 推荐关系
    pub source_ref: &'a str,
    /// 起始时刻基准：0 = 从当前有效期末（没有就 now）起算
    pub base: i64,
    /// 固定天数；与 `months` 二选一
    pub days: i64,
    /// 自然月数；>0 时优先
    pub months: i64,
    /// 当前时刻（判断已有订阅是否仍有效）
    pub now: i64,
}

/// 权益顺延窗口：同套餐从当前有效期末接续；`base > 0` 且晚于当前有效期末时从 `base` 起算
/// （如购买从到账时刻起算）；没有有效订阅时从 `base` 与 `now` 的较大者开始。
/// 返回（开始时刻，结束时刻）。`grant_subscription` 与兑换预览共用这一份规则。
pub fn extend_window(
    existing_end: Option<i64>,
    base: i64,
    days: i64,
    months: i64,
    now: i64,
) -> (i64, i64) {
    let start = match existing_end {
        // base = 0：同套餐从当前有效期末顺延
        Some(end) if base == 0 => end,
        // base > 0：续费从当前有效期末顺延；base 晚于期末（如过期后到账）时从 base 起算
        Some(end) => base.max(end),
        // 没有有效订阅：从 base 与 now 的较大者开始
        None => base.max(now),
    };
    let end = if months > 0 {
        add_months(start, months)
    } else {
        start + days * 86_400
    };
    (start, end)
}

/// 给租户加一段订阅（购买/赠送/兑换码/推荐/补偿通用），从 `base`（0 = 从 now/当前有效期末）起算。
///
/// 队列语义：同套餐从当前有效期末顺延；高配套餐可覆盖低配顺延；`days` 与 `months` 二选一
/// （`months > 0` 用自然月，`days > 0` 用固定天）。返回（实际开始，实际结束）。
pub async fn grant_subscription(
    tx: &mut SqliteConnection,
    spec: GrantSpec<'_>,
) -> Result<(i64, i64)> {
    let GrantSpec {
        tenant_id,
        tier,
        source,
        source_ref,
        base,
        days,
        months,
        now,
    } = spec;
    if Tier::from_subscription(tier.as_str()).is_none() {
        bail!("只能发放有效的付费会员档位");
    }
    let existing_end = crate::membership::queue_end(tx, TenantId(tenant_id), now).await?;
    let (start, end) = extend_window(existing_end, base, days, months, now);
    let r = sqlx::query(
        "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
         VALUES (?, ?, 'active', ?, ?, ?, ?, ?) \
         ON CONFLICT(tenant_id, source, source_ref) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(tier.as_str())
    .bind(source)
    .bind(source_ref)
    .bind(start)
    .bind(end)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if r.rows_affected() == 0 {
        bail!("同一个来源重复发放（{source}/{source_ref}）");
    }
    sqlx::query(
        "INSERT INTO membership_events (tenant_id, kind, tier, days, order_no, operator, reason, old_end_at, new_end_at, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(tenant_id)
    .bind(source)
    .bind(tier.as_str())
    .bind(if months > 0 { months * 30 } else { days })
    .bind(if source == "purchase" { source_ref } else { "" })
    .bind("")
    .bind(format!("{source}:{source_ref}"))
    .bind(existing_end)
    .bind(end)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    Ok((start, end))
}

/// 续费回馈（方案 §3.4）：到期前 7 天内完成续费（任意周期）赠送 15 天同档会员时长。
pub const RENEWAL_BONUS_DAYS: i64 = 15;
/// 续费回馈窗口：当前有效期只剩这么多天以内时续费才算「到期前续费」。
pub const RENEWAL_WINDOW_SECS: i64 = 7 * 86_400;

/// 购买订单结算后的统一发放：主权益（`purchase`）+ 到期前 7 天内续费的回馈 15 天。
/// 幂等：主权益按 `(tenant_id, 'purchase', order_no)`、回馈按 `(tenant_id, 'renewal', order_no)`
/// 唯一；同一订单重复调用会被 `grant_subscription` 的唯一约束挡住。
/// 返回（主权益结束时间，回馈结束时间）——没有回馈时第二项为 `None`。
pub async fn grant_order_purchase(
    tx: &mut SqliteConnection,
    order: &Order,
    base: i64,
    now: i64,
) -> Result<(i64, Option<i64>)> {
    let tier = Tier::from_plan(&order.tier).unwrap_or(Tier::Free);
    // 购买前是否处于「到期前 7 天内」：看已有有效订阅（不含本次）的最晚到期时间
    let existing_end = crate::membership::queue_end(tx, TenantId(order.tenant_id), now).await?;
    let (_, end) = grant_subscription(
        tx,
        GrantSpec {
            tenant_id: order.tenant_id,
            tier,
            source: "purchase",
            source_ref: &order.order_no,
            base,
            days: 0,
            months: order.months,
            now,
        },
    )
    .await?;
    let renewing_soon = existing_end
        .map(|e| e > now && e - now <= RENEWAL_WINDOW_SECS)
        .unwrap_or(false);
    let bonus_end = if renewing_soon && tier != Tier::Free {
        let source_ref = format!("renewal:{}", order.order_no);
        let (_, bonus_end) = grant_subscription(
            tx,
            GrantSpec {
                tenant_id: order.tenant_id,
                tier,
                source: "renewal",
                source_ref: &source_ref,
                base: 0,
                days: RENEWAL_BONUS_DAYS,
                months: 0,
                now,
            },
        )
        .await?;
        Some(bonus_end)
    } else {
        None
    };
    Ok((end, bonus_end))
}

/// 是否存在需要后台查账的活跃订单（P3-2）：最近 24 小时有下单/到账，或仍有部分付款订单。
/// 活跃期持续每 30 秒查账，用于及时发现重复付款与延迟到账；更早的漏单由日终对账按 7 天回溯补结算。
pub async fn needs_reconcile(pool: &SqlitePool, now: i64) -> Result<bool> {
    let active = now - ACTIVITY_WINDOW_SECS;
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM billing_orders \
         WHERE created_at > ? OR (paid_at IS NOT NULL AND paid_at > ?) OR status = 'partial' LIMIT 1",
    )
    .bind(active)
    .bind(active)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// 后台查账一次：最近 24 小时有支付活动或存在部分付款订单时调用支付宝；
/// 查询窗口从最早相关订单的下单时间起（最多回溯 31 天）。
/// 返回（查询到的流水条数，匹配到订单数，进待认领数）。
pub async fn reconcile_once(
    pool: &SqlitePool,
    cfg: &AlipayConfig,
    now: i64,
) -> Result<(usize, usize, usize)> {
    expire_orders(pool, now).await?;
    if !needs_reconcile(pool, now).await? {
        return Ok((0, 0, 0));
    }
    let active = now - ACTIVITY_WINDOW_SECS;
    let earliest: Option<i64> = sqlx::query_scalar(
        "SELECT MIN(created_at) FROM billing_orders \
         WHERE created_at > ? OR (paid_at IS NOT NULL AND paid_at > ?) OR status = 'partial'",
    )
    .bind(active)
    .bind(active)
    .fetch_one(pool)
    .await?;
    let earliest = earliest.unwrap_or(now).min(now);
    let start = earliest - MATCH_LOOKBACK_SECS;
    let end = now;
    // 跨度超过 31 天：只查最近 31 天（支付宝账务明细单次查询上限）
    let start = start.max(end - MAX_QUERY_DAYS * 86_400);
    let (start_s, end_s) = format_dt(start, end);
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("创建支付宝 HTTP 客户端失败")?;
    let (txns, _total) = fetch_account_log(cfg, &http, &start_s, &end_s).await?;
    let mut paid = 0;
    let mut unmatched = 0;
    for txn in &txns {
        match process_transaction(pool, txn, now).await? {
            MatchOutcome::Paid(_) => paid += 1,
            MatchOutcome::Unmatched(_) => unmatched += 1,
            MatchOutcome::Duplicate | MatchOutcome::Ignored => {}
        }
    }
    Ok((txns.len(), paid, unmatched))
}

/// 把时间戳区间格式化为北京时间 `YYYY-MM-DD HH:MM:SS`（查账请求参数用）。
pub fn format_dt(start_ts: i64, end_ts: i64) -> (String, String) {
    let tz = chrono_tz::Asia::Shanghai;
    let s = DateTime::from_timestamp(start_ts, 0)
        .map(|d| d.with_timezone(&tz).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let e = DateTime::from_timestamp(end_ts, 0)
        .map(|d| d.with_timezone(&tz).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    (s, e)
}

/// 测试辅助：生成测试密钥、签名网关响应。集成测试（独立 crate）也用得到。
#[doc(hidden)]
pub mod testkit {
    use super::*;

    /// 测试用密钥与 mock 网关配置。
    pub struct TestAlipay {
        pub cfg: AlipayConfig,
        pub private: RsaPrivateKey,
    }

    pub fn test_alipay(prefix: &str) -> TestAlipay {
        let mut rng = rand::thread_rng();
        let private = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let public = RsaPublicKey::from(&private);
        let private_pem =
            rsa::pkcs8::EncodePrivateKey::to_pkcs8_pem(&private, rsa::pkcs8::LineEnding::LF)
                .unwrap()
                .to_string();
        let public_pem = public
            .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
            .to_string();
        TestAlipay {
            cfg: AlipayConfig {
                app_id: "2021000000000000".into(),
                app_private_pem: private_pem,
                alipay_public_pem: public_pem,
                gateway: format!("{prefix}/gateway.do"),
            },
            private,
        }
    }

    /// 模拟支付宝网关：校验请求签名，返回带签名的响应。
    pub fn sign_response(private: &RsaPrivateKey, response_key: &str, node: &Value) -> String {
        let frag = serde_json::to_string(node).unwrap();
        let key = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(private.clone());
        let sig = key.sign(frag.as_bytes());
        format!(
            "{{\"{response_key}\":{frag},\"sign\":\"{}\"}}",
            base64_encode(&sig.to_bytes())
        )
    }
}

#[cfg(test)]
#[path = "billing_tests.rs"]
mod tests;
