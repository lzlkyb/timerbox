use super::*;

/// New API 一族的约定：接口路径、字段名与页面文案。
///
/// 依据是上游公开源码（`/api/status`、`/api/user/checkin`、`/api/user/self`、
/// `/api/oauth/:provider`）与站点前端的按钮文案。各分支版本有出入的地方
/// （比如注销接口、有没有独立签到）由探测逐项确认，不写死在这里。
/// 程序类型的标识
pub const KIND: &str = "new-api";
/// 公开的状态接口：不用登录
pub const STATUS_API: &str = "/api/status";
pub const LOGIN_PATH: &str = "/login";
/// 只读的登录态与账号接口
pub const SELF_API: &str = "/api/user/self";
/// 退出接口（旧版分支的约定；新版改成了 `POST /api/user/auth/logout`）
pub const LOGOUT_API: &str = "/api/user/logout";
/// 独立签到的状态查询与动作接口：同一个路径，GET 查、POST 签
pub const CHECKIN_API: &str = "/api/user/checkin";
/// 签到按钮所在的后台页面
pub const CHECKIN_PAGE: &str = "/console";
pub const CHECKIN_BUTTON: &str = "签到";
/// 状态接口 `data` 里「今天已签到」的字段；上游是 `data.stats.checked_in_today`
pub const DONE_FIELD: &str = "stats.checked_in_today";
/// 签到接口 `data` 里「这次签到了」的字段：上游返回 `data.quota_awarded`。
/// 今天已经签过时上游给的是 200 + 顶层 `success:false`，不在这里判。
pub const RECEIPT_FIELD: &str = "quota_awarded";

/// 状态接口里探测要用的几项。
#[derive(Debug, Default)]
pub(super) struct StatusFacts {
    pub(super) label: String,
    pub(super) version: Option<String>,
    /// 开了的登录方式（id 与内置目录一致）
    pub(super) oauth: Vec<&'static str>,
    pub(super) checkin_enabled: Option<bool>,
    pub(super) turnstile: bool,
    pub(super) quota_per_unit: Option<u64>,
}

/// 解读 `/api/status`。不是 New API 一族的形状时返回 `None`：
/// 认不出就不猜，免得给用户生成一个跑不通的模板。
pub(super) fn read_status(body: &Value) -> Option<StatusFacts> {
    let data = body.get("data")?.as_object()?;
    // New API 一族的身份：这几个字段从最早的 one-api 起就有
    if !data.contains_key("version")
        || !data.contains_key("system_name")
        || !data.contains_key("quota_per_unit")
    {
        return None;
    }
    let flag = |key: &str| body["data"][key].as_bool().unwrap_or(false);
    let oauth = template::provider_ids()
        .into_iter()
        .filter(|id| flag(&format!("{id}_oauth")))
        .collect();
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(StatusFacts {
        label: text("system_name").unwrap_or_default(),
        version: text("version"),
        oauth,
        checkin_enabled: data.get("checkin_enabled").and_then(Value::as_bool),
        turnstile: flag("turnstile_check"),
        quota_per_unit: data.get("quota_per_unit").and_then(Value::as_u64),
    })
}

/// 有没有独立签到。`route` 是不带凭据访问签到接口的结果 `(HTTP 状态, 正文)`。
///
/// 一处必须小心的坑：New API 的登录中间件对**所有** `/api/user/*` 都回
/// 401，连 `/api/user/self` 也一样。所以 401 只能说明「这条路要登录」，
/// 不能说明「这个接口存在」—— 拿它当证据，会把靠重新登录签到的旧分支
/// （AgentRouter 就是）全判成「有独立签到按钮」，生成一个点不到的模板。
/// 因此调用方要先拿 `self_api` 做对照，只有「签到接口要登录、账号接口
/// 不要」时，401 才是可信的存在性证据，这个对照由 `guarded` 传进来。
///
/// `checkin_enabled` 只作旁证：旧分支没有这个字段，新分支的字段先于功能上线。
pub(super) fn classify_checkin(
    flag: Option<bool>,
    route: Option<&(u16, Value)>,
    guarded: bool,
) -> CheckinKind {
    match route {
        // 全站都要登录：问不出真假，只信字段；字段也没有就按最保守的
        // 「登录即签到」—— 登录流程一定走得通，而点一个不存在的按钮必失败。
        Some((401 | 403, _)) if guarded => match flag {
            Some(true) => CheckinKind::Independent,
            _ => CheckinKind::OnLogin,
        },
        Some((401 | 403, _)) => CheckinKind::Independent,
        Some((200, body)) if body["success"] == false => {
            // 接口在，但站点拒绝了未登录之外的请求：多半是没开签到
            if flag == Some(true) {
                CheckinKind::Independent
            } else {
                CheckinKind::None
            }
        }
        // 没有这个接口：旧分支靠「登录即签到」，由字段或默认来定
        Some((404, _)) | None if flag != Some(true) => CheckinKind::OnLogin,
        Some(_) | None => CheckinKind::Independent,
    }
}
