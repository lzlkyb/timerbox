//! 云端连接状态：地址、设备令牌、上次同步。落盘走 `cloud.dat`（整体加密）。
//!
//! 默认地址编译进二进制（`TIMERBOX_CLOUD_ORIGIN`），用户可以改；空地址表示用默认。
//! 这里不碰 `config.dat`：设备令牌是凭据，不进那份「界面会回传」的配置。

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use url::Url;

/// 进程内每次成功写盘就自增一次：同步线程据此判断手里的缓存还新不新。
static SAVE_GEN: AtomicU64 = AtomicU64::new(0);

/// 当前写盘代号。配合 [`load`] 的调用方做缓存：代号没变就没必要再读盘解密。
pub fn generation() -> u64 {
    SAVE_GEN.load(Ordering::SeqCst)
}

/// 官方云端地址。发布构建用 `TIMERBOX_CLOUD_ORIGIN` 覆盖；没设时用占位常量。
///
/// 占位值只服务于开发与自托管：`is_placeholder()` 能认出它，界面据此提示
/// 「官方服务器还没配，请填自己的地址」，而不是让用户对着一个不存在的域名点
/// 「测试连接」。发布包不该带着它 —— CI 里由 `check-cloud-origin.mjs` 拦。
pub const DEFAULT_ORIGIN: &str = match option_env!("TIMERBOX_CLOUD_ORIGIN") {
    // 空白与空串一律当作没设：`TIMERBOX_CLOUD_ORIGIN= ` 编译出来的地址连不上，
    // 却会让「有没有配」这件事看起来像是配了
    Some(v) if !is_blank(v) => v,
    _ => "https://timerbox.example.com",
};

/// 编译期常量里判断「是否空白」：`str::trim` 不是 const，用逐字节写法代替。
const fn is_blank(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            _ => return false,
        }
    }
    true
}

/// 这个地址是不是那个示例域名：是的话说明官方服务器没配。
pub fn is_placeholder(origin: &str) -> bool {
    let origin = origin.trim();
    origin.is_empty() || origin.contains("timerbox.example.com")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudState {
    /// 用户自定义地址；空串 = 用默认
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub device_id: i64,
    /// 旧设备按原范围推送，避免整份替换时删掉网页上的镜像。
    #[serde(default)]
    pub cloud_tasks_only: bool,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub email: String,
    /// App 内按需登录的用户会话，与后台运行所用的设备令牌分开保存。
    #[serde(default)]
    pub account_token: String,
    #[serde(default)]
    pub account_email: String,
    #[serde(default)]
    pub account_is_admin: bool,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub paired_at: i64,
    #[serde(default)]
    pub last_sync: i64,
    #[serde(default)]
    pub last_error: String,
    /// 云端执行记录读到哪了：已经记下的那一条的 `created_at`（Unix 秒）。
    ///
    /// 0 = 还没开始读。配对成功时置成「现在」，更早的记录不回放 —— 那些不是这台
    /// 设备托付给云端跑出来的。
    #[serde(default)]
    pub cloud_runs_since: i64,
    /// `cloud_runs_since` 那一秒里已经记下的运行 id。
    ///
    /// 拉记录时固定回看一秒（同一秒里晚写入的记录，严格大于的查询会永远漏掉），
    /// 靠这份名单把那一秒里记过的认出来。只存最新那一秒的，不会越积越多。
    #[serde(default)]
    pub cloud_run_edge: Vec<String>,
    /// 升级后是否已经回填过历史云端记录的原因（一次性）。
    ///
    /// 旧版本只把「云端执行失败」落进日志，没带服务端给的原因；新版本第一次同步时
    /// 按最近一段时间的记录重新取一次 `detail`，只改写那些旧套话记录。成功一次就置位。
    #[serde(default)]
    pub cloud_detail_backfilled: bool,
    /// 回填已经试了几次。旧云端不返回 `detail` 时不能无限期每 30 秒问一次：
    /// 连续几次都拿不到原因就放弃（正常升级顺序是先升云端再升桌面端，这里用不上）。
    #[serde(default)]
    pub cloud_detail_backfill_tries: u8,
    /// 云端不再认这台电脑之后留下的一句说明：设备被吊销了，任务已改回本机执行。
    /// 给设置页的云端面板看，重新配对时清掉。
    #[serde(default)]
    pub revoked_notice: String,
    /// 凭据上传失败的原因，按凭据地址（`kind:subject`）记。
    ///
    /// 与 `last_error` 分开：快照推送成功会清 `last_error`，而「密码改了没传上去」
    /// 不能被下一次同步顺手抹掉 —— 那正是用户回头查时最需要看到的一条。
    /// 只在下一次**同一份**凭据上传成功时才消失。
    #[serde(default)]
    pub cred_issues: BTreeMap<String, String>,
    /// 云端手里那份凭据是哪个账号（已掩码），按凭据地址记。
    ///
    /// 任务卡据此显示「云端使用 138****0000」；和本地当前账号不一致，就说明
    /// 云端那份还是旧的。只存掩码，凭据本身从不落盘到这个文件。
    #[serde(default)]
    pub cred_labels: BTreeMap<String, String>,
    /// 最近一次从 `/api/meta` 看到的快照协议版本（0 = 还不知道）。
    #[serde(default)]
    pub server_snapshot_schema: u32,
    /// 刷步凭据是否已经按账号主体（`zepp-account:<account_id>`）存好。
    /// 新云端（schema ≥ 3）配对后首次同步会完成一次旧 `default` 迁移。
    #[serde(default)]
    pub zepp_accounts_migrated: bool,
    /// 迁移完成后旧的 `zepp-account:default` 还没删掉，下次同步重试。
    #[serde(default)]
    pub zepp_default_pending_cleanup: bool,
}

impl CloudState {
    pub fn paired(&self) -> bool {
        !self.token.is_empty()
    }

    /// 云端已经支持刷步按账号存凭据，且这台设备的旧凭据已完成迁移。
    pub fn supports_zepp_accounts(&self) -> bool {
        self.server_snapshot_schema >= 3 && self.zepp_accounts_migrated
    }

    /// 云端已经支持刷步的扩展参数（固定/分段/递增、上限、补写、指定设备、每日浮动等）。
    /// 旧云端（schema ≤ 3）会忽略这些参数并按旧行为执行，所以新模式不能发过去。
    pub fn supports_step_modes(&self) -> bool {
        self.server_snapshot_schema >= 4
    }

    /// 从「现在」开始读云端执行记录：更早的不回放。
    pub fn start_cloud_runs_at(&mut self, now: i64) {
        // 0 是「还没开始读」的记号，时钟再离谱也不能存成它
        self.cloud_runs_since = now.max(1);
        self.cloud_run_edge.clear();
    }

    /// 实际使用的地址：自定义优先，否则默认。
    pub fn server_origin(&self) -> String {
        if self.origin.is_empty() {
            DEFAULT_ORIGIN.to_string()
        } else {
            self.origin.clone()
        }
    }
}

pub fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("cloud.dat")
}

/// 断开后的状态：只留用户填的地址（方便再连别的服务器），令牌、账号、同步游标都清掉。
pub fn disconnected(st: &CloudState) -> CloudState {
    CloudState {
        origin: st.origin.clone(),
        account_token: st.account_token.clone(),
        account_email: st.account_email.clone(),
        account_is_admin: st.account_is_admin,
        ..Default::default()
    }
}

/// 读连接状态。文件不存在、损坏、解不开都退回默认值：这只是一条连接记录，
/// 丢了最多重新配对，不能因此让整个应用起不来。
pub fn load(data_dir: &Path) -> CloudState {
    try_load(data_dir).unwrap_or_default()
}

// 配置损坏时不能把自托管实例的统计误投到默认服务器。
pub(crate) fn try_load(data_dir: &Path) -> Option<CloudState> {
    let raw = match std::fs::read(file(data_dir)) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(CloudState::default()),
        Err(_) => return None,
    };
    let Ok(text) = String::from_utf8(raw) else {
        log::warn!("cloud.dat 不是文本，忽略");
        return None;
    };
    let Ok(plain) = crate::store::decrypt(text.trim()) else {
        log::warn!("cloud.dat 解不开（密钥或文件损坏），按未连接处理");
        return None;
    };
    serde_json::from_slice(&plain)
        .inspect_err(|e| {
            log::warn!("cloud.dat 内容不合法，按未连接处理: {e}");
        })
        .ok()
}

pub fn save(data_dir: &Path, st: &CloudState) -> Result<()> {
    let json = serde_json::to_vec(st)?;
    let enc = crate::store::encrypt(&json)?;
    crate::atomic::write(&file(data_dir), enc.as_bytes())?;
    SAVE_GEN.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// 只更新错误状态：不动令牌与地址。
pub fn note_error(data_dir: &Path, message: &str) {
    let mut st = load(data_dir);
    if st.last_error == message {
        return;
    }
    st.last_error = message.chars().take(300).collect();
    if let Err(e) = save(data_dir, &st) {
        log::warn!("记录云端错误状态失败: {e}");
    }
    if let Err(e) = crate::run_log::append_cloud_event(data_dir, "同步连接", message) {
        log::warn!("写入云端系统日志失败: {e}");
    }
}

/// 记一条凭据问题：同一份凭据只留最新的一条原因。
///
/// 写在这里而不是 `last_error`，是因为它只能由「这份凭据重新上传成功」来解除 ——
/// 一次成功的快照推送不代表云端手里的密码是对的。
pub fn note_cred_issue(data_dir: &Path, key: &str, message: &str) {
    let previous = load(data_dir).cred_issues.get(key).cloned();
    edit(data_dir, |st| {
        let message = message.chars().take(300).collect();
        st.cred_issues.insert(key.to_string(), message);
    });
    if previous.as_deref() != Some(message)
        && let Err(e) = crate::run_log::append_cloud_event(data_dir, "云端凭据更新失败", message)
    {
        log::warn!("写入云端凭据问题日志失败: {e}");
    }
}

/// 这份凭据刚上传成功：它之前那条问题不再成立。
pub fn clear_cred_issue(data_dir: &Path, key: &str) {
    edit(data_dir, |st| {
        st.cred_issues.remove(key);
    });
}

/// 记住云端手里这份凭据是哪个账号（掩码）：任务卡要显示给用户看。
pub fn remember_cred(data_dir: &Path, key: &str, label: &str) {
    edit(data_dir, |st| {
        st.cred_labels.insert(key.to_string(), label.to_string());
    });
}

/// 服务器上这份凭据没了：标签与问题一起丢掉。
pub fn forget_cred(data_dir: &Path, key: &str) {
    edit(data_dir, |st| {
        st.cred_labels.remove(key);
        st.cred_issues.remove(key);
    });
}

/// 读出来、改一处、写回去。这些字段都是「谁先写谁算」的状态记录，
/// 丢一次最多让提示晚一条，不值得为它加锁。
fn edit(data_dir: &Path, change: impl FnOnce(&mut CloudState)) {
    let mut st = load(data_dir);
    change(&mut st);
    if let Err(e) = save(data_dir, &st) {
        log::warn!("保存云端状态失败: {e}");
    }
}

/// 解析后的地址：[`origin`](Self::origin) 是规范形式，
/// [`insecure`](Self::insecure) 表示它在明文 http 上、且不是回环地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedOrigin {
    pub origin: String,
    /// 明文且非回环。凭据会在网络上裸传，只该用于自建内测。
    pub insecure: bool,
}

/// 把用户填的地址规范成 origin。空串合法（表示用默认）。
///
/// 只认 https；http 只放行回环地址（本地调试）。不带路径、查询串、用户信息。
///
/// 这是**默认**口径。放行明文 https 以外的地址是 [`normalize_origin_loose`]，
/// 那条路会返回 `insecure` 标记，由调用方决定是否提示。
pub fn normalize_origin(raw: &str) -> Result<String, String> {
    let parsed = parse_origin(raw)?;
    if parsed.insecure {
        return Err("云端地址必须用 https".into());
    }
    Ok(parsed.origin)
}

/// 同 [`normalize_origin`]，但**允许**明文 http 的非回环地址。
///
/// 用途只有一个：内网 / 自建服务器早期联调，还没有证书的时候。
/// 调用方拿到 `insecure: true` 应当明确告知用户「令牌会明文传输」。
pub fn normalize_origin_loose(raw: &str) -> Result<ParsedOrigin, String> {
    parse_origin(raw)
}

fn parse_origin(raw: &str) -> Result<ParsedOrigin, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(ParsedOrigin {
            origin: String::new(),
            insecure: false,
        });
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let url = Url::parse(&with_scheme).map_err(|_| "云端地址格式不对".to_string())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("云端地址不能带用户名或密码".into());
    }
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err("云端地址只能用 http 或 https".into());
    }
    let host = url.host_str().unwrap_or_default();
    let loopback = matches!(host, "127.0.0.1" | "localhost" | "::1");
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err("只填站点地址，不要带路径或参数".into());
    }
    Ok(ParsedOrigin {
        origin: url.origin().ascii_serialization(),
        insecure: scheme == "http" && !loopback,
    })
}

/// 配对码：去掉空白与横线，统一大写。
pub fn normalize_code(code: &str) -> String {
    code.trim().to_ascii_uppercase().replace([' ', '-'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_cloud_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn origin_normalization_is_strict() {
        assert_eq!(
            normalize_origin("timerbox.example.com").unwrap(),
            "https://timerbox.example.com"
        );
        assert_eq!(
            normalize_origin("https://timerbox.example.com/").unwrap(),
            "https://timerbox.example.com"
        );
        assert_eq!(normalize_origin("").unwrap(), "");
        assert!(normalize_origin("http://timerbox.example.com").is_err());
        assert!(normalize_origin("http://127.0.0.1:8080").is_ok());
        assert!(normalize_origin("https://timerbox.example.com/api").is_err());
        assert!(normalize_origin("https://u:p@timerbox.example.com").is_err());
    }

    /// 宽松口径放行明文公网地址，但必须**标记**出来，不能悄悄放过。
    #[test]
    fn loose_origin_allows_plain_http_but_marks_it() {
        let p = normalize_origin_loose("http://43.143.88.91:8080").unwrap();
        assert_eq!(p.origin, "http://43.143.88.91:8080");
        assert!(p.insecure, "明文公网地址必须被标记为 insecure");

        let p = normalize_origin_loose("https://timerbox.example.com").unwrap();
        assert_eq!(p.origin, "https://timerbox.example.com");
        assert!(!p.insecure, "https 不是 insecure");

        let p = normalize_origin_loose("http://127.0.0.1:8080").unwrap();
        assert!(!p.insecure, "回环地址豁免");

        assert_eq!(normalize_origin_loose("").unwrap().origin, "");

        // 其余校验不因为宽松而失效
        assert!(normalize_origin_loose("http://h/api").is_err());
        assert!(normalize_origin_loose("http://u:p@h").is_err());
        assert!(normalize_origin_loose("ftp://h").is_err());
    }

    /// 令牌不能以明文躺在 cloud.dat 里。
    #[test]
    fn token_is_not_stored_in_plaintext() {
        let dir = tmp();
        let st = CloudState {
            origin: String::new(),
            device_id: 7,
            token: "secret-device-token".into(),
            email: "a@b.co".into(),
            ..Default::default()
        };
        save(&dir, &st).unwrap();
        let raw = std::fs::read_to_string(file(&dir)).unwrap();
        assert!(!raw.contains("secret-device-token"));

        let back = load(&dir);
        assert_eq!(back, st, "字段要能原样读回");
        assert_eq!(back.server_origin(), DEFAULT_ORIGIN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 文件坏了不 panic，按未连接处理。
    #[test]
    fn corrupt_state_falls_back_to_unpaired() {
        let dir = tmp();
        std::fs::write(file(&dir), b"not a valid cipher").unwrap();
        let st = load(&dir);
        assert!(!st.paired());
        assert_eq!(st.server_origin(), DEFAULT_ORIGIN);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pairing_code_is_normalized() {
        assert_eq!(normalize_code(" ab-12 cd "), "AB12CD");
    }

    /// 占位地址要能被认出来：界面靠它提示「请填自己的服务器」。
    #[test]
    fn placeholder_origin_is_recognized() {
        assert!(is_placeholder("https://timerbox.example.com"));
        assert!(is_placeholder("https://timerbox.example.com/"));
        assert!(is_placeholder("  "));
        // 真域名不能被误判：contains 只匹配那个具体主机名
        assert!(!is_placeholder("https://timerbox.mydomain.cn"));
        assert!(!is_placeholder("https://example.com"));
    }

    /// 编译期常量里不能出现只有空白的情况：那种地址连不上，却看起来像「配了」。
    #[test]
    fn compile_time_origin_is_never_blank() {
        assert!(!DEFAULT_ORIGIN.trim().is_empty());
    }

    /// 加云端执行之前的 cloud.dat 没有游标这两个字段：读进来是「还没开始读」。
    #[test]
    fn cloud_run_cursor_roundtrips_and_defaults_to_not_started() {
        let dir = tmp();
        let mut st = CloudState {
            token: "t".into(),
            ..Default::default()
        };
        save(&dir, &st).unwrap();
        let back = load(&dir);
        assert_eq!(back.cloud_runs_since, 0);
        assert!(back.cloud_run_edge.is_empty());

        st.start_cloud_runs_at(1_700_000_000);
        st.cloud_run_edge = vec!["r1".into(), "r2".into()];
        save(&dir, &st).unwrap();
        assert_eq!(load(&dir), st, "游标要能原样读回，重启后不重复记");

        st.start_cloud_runs_at(0);
        assert_eq!(st.cloud_runs_since, 1, "0 是记号，不能当成时间戳存");
        assert!(st.cloud_run_edge.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 断开只留地址：令牌、账号、游标、吊销说明都不带走。
    #[test]
    fn disconnecting_keeps_only_the_address() {
        let st = CloudState {
            origin: "https://cloud.example.com".into(),
            token: "t".into(),
            email: "a@b.co".into(),
            last_error: "设备令牌无效或已吊销".into(),
            revoked_notice: "被吊销了".into(),
            cred_issues: [("zepp-account:default".to_string(), "没传上去".to_string())].into(),
            cred_labels: [(
                "zepp-account:default".to_string(),
                "138****0000".to_string(),
            )]
            .into(),
            ..Default::default()
        };
        let next = disconnected(&st);
        assert_eq!(next.origin, "https://cloud.example.com");
        assert!(!next.paired());
        assert!(next.last_error.is_empty());
        assert!(next.revoked_notice.is_empty());
        assert!(
            next.cred_issues.is_empty(),
            "换了服务器，旧凭据的提示一律作废"
        );
        assert!(next.cred_labels.is_empty());
    }

    /// 凭据问题与「云端用的是哪个账号」都要落盘，而且前者不受一次成功同步的影响：
    /// `last_error` 清了不等于云端手里的密码是新的。
    #[test]
    fn credential_issues_survive_a_successful_sync() {
        let dir = tmp();
        let key = "zepp-account:default";
        note_cred_issue(&dir, key, "密码没有传上去");
        remember_cred(&dir, key, "138****0000");

        // 快照推送成功做的事：只清 last_error
        let mut st = load(&dir);
        st.last_error.clear();
        save(&dir, &st).unwrap();

        let st = load(&dir);
        assert_eq!(
            st.cred_issues.get(key).map(String::as_str),
            Some("密码没有传上去")
        );
        assert_eq!(
            st.cred_labels.get(key).map(String::as_str),
            Some("138****0000")
        );

        // 同一份凭据重新上传成功：问题解除，标签换成新的
        clear_cred_issue(&dir, key);
        remember_cred(&dir, key, "139****1111");
        let st = load(&dir);
        assert!(st.cred_issues.is_empty());
        assert_eq!(
            st.cred_labels.get(key).map(String::as_str),
            Some("139****1111")
        );

        // 服务器上那份删掉了：两个都不留
        note_cred_issue(&dir, key, "又失败了");
        forget_cred(&dir, key);
        let st = load(&dir);
        assert!(st.cred_issues.is_empty() && st.cred_labels.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 吊销说明要能落盘、重启后还在；加这个字段之前的 cloud.dat 读出来是空的。
    #[test]
    fn revoked_notice_roundtrips_and_defaults_to_empty() {
        let dir = tmp();
        let mut st = CloudState::default();
        save(&dir, &st).unwrap();
        assert!(load(&dir).revoked_notice.is_empty());

        st.revoked_notice = "设备已在网页上被吊销".into();
        save(&dir, &st).unwrap();
        assert_eq!(load(&dir).revoked_notice, "设备已在网页上被吊销");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
