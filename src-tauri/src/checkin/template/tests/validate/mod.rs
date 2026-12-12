//! 校验、导航白名单与用户站点的规范化。

use super::{Case, balance, custom_site, tpl};
use crate::checkin::template::{
    Action, CUSTOM_PREFIX, InteractiveRule, LoginMethod, SiteTemplate, StatusQuery, all, custom,
    find, is_private_literal, is_public_host, provider, redact, resolve,
};
use crate::config::AppConfig;
use url::Url;

mod host;
mod site;
