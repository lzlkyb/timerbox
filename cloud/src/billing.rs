//! 会员计费：订单、支付宝个人收款码查账、金额偏移匹配与幂等结算。
//!
//! 方案见 `docs/云端付费会员制方案.md` §6。要点：
//! - 价格与服务端算的应付金额（含几分钱偏移）是唯一真相；客户端只传套餐与周期；
//! - 查账只认支付宝网关里 `direction == "收入"` 的那一腿（同一笔业务有 `_101/_102` 两腿，
//!   收入 + 支出，只取收入），并用 `(channel, trade_no)` 唯一约束防重复结算；
//! - 订单 15 分钟过期，过期后不再匹配；过期后到账、金额不符、重复付款进待认领流水。

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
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
pub const ORDER_TTL_SECS: i64 = 15 * 60;
/// 已打开待匹配订单的查询起点向前多看的秒数（下单与到账可能有几秒差）。
pub const MATCH_LOOKBACK_SECS: i64 = 120;
/// 支付宝账务明细单次查询最大跨度 31 天。
pub const MAX_QUERY_DAYS: i64 = 31;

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
        let page_total = node["total_size"].as_i64().unwrap_or(0);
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
}

fn order_no() -> String {
    format!("TB{}", crate::auth::random_token(12).to_uppercase())
}

/// 管理员补开订单用的订单号（与普通订单同格式，便于用户侧识别与查询）。
pub fn reopen_order_no() -> String {
    order_no()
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
    if let Some(old) = sqlx::query_as::<_, Order>(
        "SELECT order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, \
                price_version, status, pay_trade_no, created_at, expires_at, paid_at \
         FROM billing_orders WHERE tenant_id = ? AND idem_key = ?",
    )
    .bind(tenant.0)
    .bind(idem_key)
    .fetch_optional(&mut *tx)
    .await?
    {
        tx.commit().await?;
        return Ok(old);
    }
    // 首购特价：仅首单月付；用了首购资格（含退款单）就不恢复
    let used_first: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND price_kind = 'first' AND first_purchase = 1",
    )
    .bind(tenant.0)
    .fetch_one(&mut *tx)
    .await?;
    let price_kind = if used_first == 0 && months == 1 && first_purchase_cents(tier).is_some() {
        "first"
    } else {
        "regular"
    };
    let list = if price_kind == "first" {
        first_purchase_cents(tier).unwrap()
    } else {
        base
    };
    // 未关闭订单（pending 且未过期）的应付金额不能撞车；偏移 0..=99 分
    let taken: Vec<i64> = sqlx::query_scalar(
        "SELECT pay_cents FROM billing_orders WHERE status = 'pending' AND expires_at > ?",
    )
    .bind(now)
    .fetch_all(&mut *tx)
    .await?;
    let mut offset = None;
    for o in 0..100 {
        let candidate = list + o;
        if !taken.contains(&candidate) && candidate > list.saturating_sub(1) {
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
    })
}

/// 把过期仍未支付的订单关闭（待认领由查账侧处理）。返回关闭条数。
pub async fn expire_orders(pool: &SqlitePool, now: i64) -> Result<u64> {
    // 过期未支付的订单不再占用首购资格：只有真正结算过（paid/refunded）的首购单才算用掉。
    let n = sqlx::query(
        "UPDATE billing_orders SET status = 'expired', \
         first_purchase = CASE WHEN price_kind = 'first' THEN 0 ELSE first_purchase END \
         WHERE status = 'pending' AND expires_at <= ?",
    )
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
    // 候选：同金额、未关闭、下单时间在流水之前（容差前看 2 分钟），且流水不超过过期+30分钟宽限
    let candidates: Vec<Order> = sqlx::query_as(
        "SELECT order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, \
                price_version, status, pay_trade_no, created_at, expires_at, paid_at \
         FROM billing_orders \
         WHERE status = 'pending' AND pay_cents = ? AND created_at <= ? + ? \
           AND ? <= expires_at + 1800 \
         ORDER BY created_at ASC",
    )
    .bind(cents)
    .bind(paid_at)
    .bind(MATCH_LOOKBACK_SECS)
    .bind(paid_at)
    .fetch_all(&mut *tx)
    .await?;
    let outcome = if candidates.len() == 1 {
        let order = &candidates[0];
        // 时间窗：下单时间 - 120s ≤ 到账 ≤ 过期 + 30 分钟（候选 SQL 已约束，双保险）
        if paid_at >= order.created_at - MATCH_LOOKBACK_SECS
            && paid_at <= order.expires_at + 1800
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
        // 没有匹配订单：过期后到账/金额不符/未知
        let reason = classify_unmatched(&mut tx, cents, paid_at).await?;
        record_unmatched(&mut tx, txn, cents, reason, now).await?;
        MatchOutcome::Unmatched(txn.alipay_order_no.clone())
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
    let expired: Option<(String,)> = sqlx::query_as(
        "SELECT order_no FROM billing_orders WHERE status IN ('expired','paid') AND pay_cents = ? \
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
        "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ? \
         WHERE order_no = ? AND status = 'pending'",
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
    let existing_end: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND status = 'active' AND ends_at > ?",
    )
    .bind(tenant_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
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
    let existing_end: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND status = 'active' AND ends_at > ?",
    )
    .bind(order.tenant_id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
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

/// 后台查账一次：只在存在 pending 订单时调用支付宝；查询窗口覆盖最早待核对订单。
/// 返回（查询到的流水条数，匹配到订单数，进待认领数）。
pub async fn reconcile_once(
    pool: &SqlitePool,
    cfg: &AlipayConfig,
    now: i64,
) -> Result<(usize, usize, usize)> {
    expire_orders(pool, now).await?;
    let pending: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT order_no, created_at, expires_at FROM billing_orders WHERE status = 'pending' AND expires_at > ? \
         ORDER BY created_at ASC",
    )
    .bind(now)
    .fetch_all(pool)
    .await?;
    if pending.is_empty() {
        return Ok((0, 0, 0));
    }
    let earliest = pending.first().map(|p| p.1).unwrap_or(now).min(now);
    let start = earliest - MATCH_LOOKBACK_SECS;
    let end = now;
    // 跨度超过 31 天：只查最近 31 天（订单 TTL 15 分钟，正常不会超）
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
