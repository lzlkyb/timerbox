use super::*;

impl FlowState<'_> {
    pub(super) fn on_request_paused(&mut self, cdp: &mut Cdp, ev: &Event) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        if request_id.is_empty() {
            return;
        }
        let url = ev.params["request"]["url"].as_str().unwrap_or_default();
        // 暂停的请求必须给个答复，否则这次加载会一直停着
        if url.is_empty() || is_non_network(url) {
            cdp.send(
                Some(sid),
                "Fetch.continueRequest",
                json!({ "requestId": request_id }),
            );
            return;
        }
        let frame_id = ev.params["frameId"].as_str().unwrap_or_default();
        // 只有明确是子框架才按子框架处理。主框架 id 在第一次提交之前还不知道，
        // 那期间的文档请求一律当主框架看待：宁可多拦，不可放过。
        let is_subframe = self.sessions.get(sid).is_some_and(|s| {
            s.subframes.contains(frame_id)
                || s.frame_id.as_deref().is_some_and(|main| main != frame_id)
        });
        let verdict = if self.tpl.check_nav(url).is_ok() {
            None
        } else if !is_subframe {
            Some("主框架导航不在模板声明的范围内")
        } else if template::is_private_literal(url) {
            Some("子框架指向本机或私网地址")
        } else {
            None
        };
        match verdict {
            None => {
                cdp.send(
                    Some(sid),
                    "Fetch.continueRequest",
                    json!({ "requestId": request_id }),
                );
            }
            Some(reason) => {
                if self.obs.blocked.is_none() {
                    self.obs.blocked = Some(format!("{}：{reason}", template::redact(url)));
                }
                cdp.send(
                    Some(sid),
                    "Fetch.failRequest",
                    json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
                );
            }
        }
    }

    /// 请求发出：受关注的接口从这一刻起就在册，主框架文档另记地址。
    ///
    /// 回执请求必须现在就记。对端处理完直接断开连接时（「提交后回执丢失」），
    /// 不会有「收到响应」这一步；等那时才记，这次失败就看不见了，调用方只能
    /// 干等到超时才知道结果不明。
    pub(super) fn on_request_sent(&mut self, ev: &Event) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        if request_id.is_empty() {
            return;
        }
        let url = ev.params["request"]["url"].as_str().unwrap_or_default();
        let Some(s) = self.sessions.get_mut(sid) else {
            return;
        };
        // 同一个请求被重定向时这里会再来一次：以最终地址为准
        match api_of(&self.interest, &path_of(url)) {
            Some(api) => {
                s.pending.insert(
                    request_id.to_string(),
                    Pending {
                        api: api.to_string(),
                        method: ev.params["request"]["method"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        status: 0,
                        retry_after: None,
                    },
                );
            }
            None => {
                s.pending.remove(request_id);
            }
        }
        // 主框架文档：加载失败时才能报出是哪个地址打不开
        if ev.params["type"] == "Document" {
            let frame_id = ev.params["frameId"].as_str().unwrap_or_default();
            let is_subframe = s.subframes.contains(frame_id)
                || s.frame_id.as_deref().is_some_and(|m| m != frame_id);
            if !is_subframe && !is_non_network(url) {
                s.docs.insert(request_id.to_string(), template::redact(url));
            }
        }
    }

    /// 收到响应：补上状态码。loadingFinished / loadingFailed 不带响应信息，
    /// 状态码只在这里拿得到。
    pub(super) fn on_response(&mut self, ev: &Event) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        let status = ev.params["response"]["status"].as_i64().unwrap_or(0);
        let retry_after = retry_after_secs(&ev.params["response"]["headers"]);
        if let Some(s) = self.sessions.get_mut(sid)
            && let Some(entry) = s.pending.get_mut(request_id)
        {
            entry.status = status;
            entry.retry_after = retry_after;
        }
    }

    pub(super) fn on_loading_end(&mut self, ev: &Event, failed: bool) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        let Some(s) = self.sessions.get_mut(sid) else {
            return;
        };
        // 主框架文档没加载成功：这一次导航失败了
        if failed
            && let Some(url) = s.docs.remove(request_id)
            && self.obs.nav_failed.is_none()
        {
            let why = ev.params["errorText"].as_str().unwrap_or("未知原因");
            self.obs.nav_failed = Some(format!("{url}（{why}）"));
        }
        if !failed {
            s.docs.remove(request_id);
        }
        let Some(done) = s.pending.remove(request_id) else {
            return;
        };
        self.obs.hits.push(ApiHit {
            session: sid.to_string(),
            request_id: request_id.to_string(),
            api: done.api,
            method: done.method,
            status: done.status,
            retry_after: done.retry_after,
            failed,
        });
    }

    /// 导航守卫的第二道：页面跳转后再核对一次。
    pub(super) fn on_navigated(&mut self, cdp: &mut Cdp, ev: &Event) {
        let Some(sid) = ev.session_id.clone() else {
            return;
        };
        let frame = &ev.params["frame"];
        if frame.get("parentId").is_some() {
            if let (Some(id), Some(s)) = (frame["id"].as_str(), self.sessions.get_mut(&sid)) {
                s.subframes.insert(id.to_string());
            }
            return;
        }
        let (Some(frame_id), Some(url)) = (frame["id"].as_str(), frame["url"].as_str()) else {
            return;
        };
        let Some(s) = self.sessions.get_mut(&sid) else {
            return;
        };
        s.frame_id = Some(frame_id.to_string());
        s.url = url.to_string();
        s.commits += 1;
        if is_non_network(url) {
            // 导航失败后浏览器显示的错误页也算这一类
            if url.starts_with("chrome-error:") && self.obs.nav_failed.is_none() {
                self.obs.nav_failed = Some("浏览器显示错误页（地址打不开）".into());
            }
            s.consent_since = None;
            return;
        }
        let parsed = match Url::parse(url) {
            Ok(u) => u,
            Err(_) => return,
        };
        let host = parsed.host_str().unwrap_or_default();
        let path = parsed.path();
        let redacted = template::redact(url);
        if self.obs.blocked.is_none() && self.tpl.check_nav(url).is_err() {
            self.obs.blocked = Some(format!("{redacted}：主框架导航不在模板声明的范围内"));
            cdp.send(Some(&sid), "Page.stopLoading", json!({}));
        }
        if self.obs.interactive.is_none()
            && let Some(m) = self
                .tpl
                .methods
                .iter()
                .find(|m| m.interactive_hit(host, path).is_some())
        {
            self.obs.interactive = Some(Interactive {
                method: m.id.clone(),
                host: host.to_string(),
                path: path.to_string(),
            });
        }
        let Some(s) = self.sessions.get_mut(&sid) else {
            return;
        };
        if self
            .tpl
            .methods
            .iter()
            .any(|m| m.on_consent_page(host, path))
        {
            s.consent_since.get_or_insert_with(Instant::now);
        } else {
            s.consent_since = None;
        }
        if self.obs.nav.last().is_none_or(|l| l != &redacted) {
            self.obs.nav.push(redacted);
            if self.obs.nav.len() > NAV_TRACE {
                self.obs.nav.remove(0);
            }
        }
    }
}
