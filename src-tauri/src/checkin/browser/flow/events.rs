use super::*;

impl FlowState<'_> {
    pub(super) fn attach(
        &mut self,
        cdp: &mut Cdp,
        session: &str,
        target_id: &str,
        kind: TargetKind,
        resume: bool,
    ) {
        // **先把 session 记进来，再发 enable 命令。**
        // 等待命令响应期间会处理途中到达的事件（`Page.frameNavigated` 就在其中），
        // 那时 session 还不存在，事件会被静默丢掉 —— url 于是永远是空串，
        // `wait_ready` 只能一路等到超时。表现为随机失败：机器慢、前一个用例
        // 留下了负载，事件就更容易抢在 insert 之前到达。
        let first = self.sessions.is_empty();
        self.sessions.insert(
            session.to_string(),
            Session {
                target_id: target_id.to_string(),
                kind: if first && kind == TargetKind::Popup {
                    // 没有主页面时接到的第一个页面就是主页面
                    TargetKind::Main
                } else {
                    kind
                },
                frame_id: None,
                url: String::new(),
                subframes: HashSet::new(),
                pending: HashMap::new(),
                docs: HashMap::new(),
                commits: 0,
                wait_commit: None,
                consent_since: None,
            },
        );

        // **这些 enable 必须等响应，不能只 `send`。**
        // CDP 的命令是有序的，但「订阅生效」与「命令发出」不是一回事：只 send 的话
        // `Page.navigate` 可能抢在 `Page.enable` 生效之前到达，浏览器就不推
        // `Page.frameNavigated`，导航状态永远是空的。等响应能把这条边界钉死。
        // 失败只记日志：个别命令不被支持（旧版浏览器）不该让整次签到失败。
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            (
                "Network.enable",
                json!({
                    "maxTotalBufferSize": 20_000_000,
                    "maxResourceBufferSize": 5_000_000,
                }),
            ),
            (
                "Fetch.enable",
                // 只拦文档请求。拦全部请求会让「在页面里发请求并等待结果」的脚本
                // 自己等自己：那个请求被暂停，而放行它的代码正排在脚本后面。
                json!({
                    "patterns": [{ "urlPattern": "*", "resourceType": "Document", "requestStage": "Request" }]
                }),
            ),
        ] {
            if let Err(error) = cdp.call(Some(session), method, params, Duration::from_secs(5)) {
                log::warn!("{method} 未成功（{error}），{session} 的部分事件可能收不到");
            }
        }
        if let Some((ua, meta)) = &self.ua {
            let mut params = json!({ "userAgent": ua });
            if let Some(m) = meta {
                params["userAgentMetadata"] = m.clone();
            }
            if let Err(error) = cdp.call(
                Some(session),
                "Emulation.setUserAgentOverride",
                params,
                Duration::from_secs(5),
            ) {
                log::warn!("设置浏览器标识失败（不影响签到主体流程）: {error}");
            }
        }
        if resume {
            cdp.send(Some(session), "Runtime.runIfWaitingForDebugger", json!({}));
        }
    }

    pub(super) fn main_session(&self) -> Option<String> {
        self.sessions
            .iter()
            .find(|(_, s)| s.kind == TargetKind::Main)
            .map(|(id, _)| id.clone())
    }

    pub(super) fn session_url(&self, session: &str) -> String {
        self.sessions
            .get(session)
            .map(|s| s.url.clone())
            .unwrap_or_default()
    }

    pub(super) fn consent_age(&self) -> Option<Duration> {
        self.sessions
            .values()
            .filter_map(|s| s.consent_since)
            .map(|t| t.elapsed())
            .max()
    }

    /// 处理一条事件。这里只能用「发出不等」的命令：本函数在等待别的命令响应
    /// 时也会被调用，再套一层等待就会互相卡住。
    pub(super) fn handle(&mut self, cdp: &mut Cdp, ev: Event) {
        match ev.method.as_str() {
            "Fetch.requestPaused" => self.on_request_paused(cdp, &ev),
            "Network.requestWillBeSent" => self.on_request_sent(&ev),
            "Network.responseReceived" => self.on_response(&ev),
            "Network.loadingFinished" => self.on_loading_end(&ev, false),
            "Network.loadingFailed" => self.on_loading_end(&ev, true),
            "Page.frameNavigated" => self.on_navigated(cdp, &ev),
            "Page.frameAttached" => {
                if let Some(sid) = ev.session_id.as_deref()
                    && let Some(frame) = ev.params["frameId"].as_str()
                    && let Some(s) = self.sessions.get_mut(sid)
                {
                    s.subframes.insert(frame.to_string());
                }
            }
            "Target.attachedToTarget" => self.on_attached(cdp, &ev),
            "Target.detachedFromTarget" => {
                if let Some(sid) = ev.params["sessionId"].as_str() {
                    self.sessions.remove(sid);
                }
            }
            _ => {}
        }
    }

    /// 导航守卫的第一道：请求发出前判定。
    pub(super) fn on_attached(&mut self, cdp: &mut Cdp, ev: &Event) {
        let Some(new_sid) = ev.params["sessionId"].as_str() else {
            return;
        };
        let info = &ev.params["targetInfo"];
        let target_id = info["targetId"].as_str().unwrap_or_default();
        let waiting = ev.params["waitingForDebugger"].as_bool().unwrap_or(false);
        if info["type"] != "page" {
            // worker、内嵌框架等不是独立页面，没有自己的顶层导航，直接放行
            cdp.send(Some(new_sid), "Runtime.runIfWaitingForDebugger", json!({}));
            return;
        }
        // 已经在管的页面不重复接管。重新接管会清掉它的导航状态，而去问一个
        // 正卡在导航里的页面要框架树只会白等到超时。
        if self.sessions.contains_key(new_sid)
            || self.sessions.values().any(|s| s.target_id == target_id)
        {
            if waiting {
                cdp.send(Some(new_sid), "Runtime.runIfWaitingForDebugger", json!({}));
            }
            return;
        }
        self.popups += 1;
        self.attach(cdp, new_sid, target_id, TargetKind::Popup, waiting);
    }
}
