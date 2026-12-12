use super::*;

impl<'a> Flow<'a> {
    pub fn new(
        cdp: &'a mut Cdp,
        tpl: &'a SiteTemplate,
        interest: Vec<String>,
        ua: Option<(String, Option<Value>)>,
    ) -> Self {
        Self {
            cdp,
            st: FlowState {
                tpl,
                interest,
                ua,
                sessions: HashMap::new(),
                obs: Obs::default(),
                popups: 0,
            },
        }
    }

    pub fn obs(&self) -> &Obs {
        &self.st.obs
    }

    /// 接管一个标签页：布好守卫与回执捕获。`resume` 用于刚被暂停的新目标。
    ///
    /// 全部是「发出不等」的命令。同一会话上的命令按发送顺序执行，所以最后一行
    /// 的「放行」一定排在 `Fetch.enable` 之后 —— 新窗口的第一个请求一定有人守。
    pub fn attach(&mut self, session: &str, target_id: &str, kind: TargetKind, resume: bool) {
        if self.st.sessions.is_empty() {
            // 浏览器级的自动接管：页面用 window.open 开出的新窗口是**浏览器**的新目标，
            // 不是这个页面的子目标。设在页面会话上只会报出页面自己，新窗口开了也没人知道
            // （实测如此）。waitForDebuggerOnStart 让新窗口在发出第一个请求之前先停住。
            self.cdp.send(
                None,
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
            );
        }
        self.st.attach(self.cdp, session, target_id, kind, resume);
    }

    pub fn main_session(&self) -> Option<String> {
        self.st.main_session()
    }

    pub fn session_url(&self, session: &str) -> String {
        self.st.session_url(session)
    }

    /// 处理一条事件。没有事件时最多等 `timeout`；连接断开时记为 gone。
    pub fn poll(&mut self, timeout: Duration) -> bool {
        let Some(ev) = self.cdp.poll(timeout) else {
            if self.cdp.is_closed() {
                self.st.obs.gone = true;
            }
            return false;
        };
        let st = &mut self.st;
        st.handle(self.cdp, ev);
        true
    }

    /// 发命令并等它的响应。等待期间到达的事件照样处理（见模块说明）。
    pub(super) fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let st = &mut self.st;
        let cdp: &mut Cdp = self.cdp;
        cdp.call_with(session, method, params, timeout, &mut |cdp, ev| {
            st.handle(cdp, ev)
        })
    }

    /// 反复处理事件直到条件成立或到达期限。
    pub fn wait_until(
        &mut self,
        deadline: Instant,
        mut cond: impl FnMut(&Flow<'a>) -> bool,
    ) -> bool {
        loop {
            if cond(self) {
                return true;
            }
            if self.st.obs.gone {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return cond(self);
            }
            self.poll(left.min(Duration::from_millis(500)));
        }
    }

    /// 流程至今开出了几个新窗口（登录弹窗）。
    pub fn popups_opened(&self) -> u32 {
        self.st.popups
    }

    /// 某个页面主框架的导航提交次数。调用方在动作前后各取一次，比较得知
    /// 这个页面在动作之后有没有跳转。
    pub fn commits(&self, session: &str) -> u32 {
        self.st.sessions.get(session).map_or(0, |s| s.commits)
    }

    /// 停在授权确认页上已经多久（取最久的那个页面）。
    pub fn consent_age(&self) -> Option<Duration> {
        self.st.consent_age()
    }

    /// 在页面里执行一段表达式并取回它的值（必须是可序列化的）。
    pub fn eval(&mut self, session: &str, expression: &str, timeout: Duration) -> Result<Value> {
        let res = self.call(
            Some(session),
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "awaitPromise": true,
                "returnByValue": true,
            }),
            timeout,
        )?;
        if let Some(exc) = res.get("exceptionDetails") {
            let text = exc["exception"]["description"]
                .as_str()
                .or(exc["text"].as_str())
                .unwrap_or("未知异常");
            let brief: String = text.chars().take(200).collect();
            bail!("页面脚本异常: {brief}");
        }
        Ok(res["result"]["value"].clone())
    }

    /// 导航到 `url`。**只发不等**。
    ///
    /// `Page.navigate` 要等导航有结果才返回，而被守卫拦下的文档请求得等这里
    /// 回去处理事件之后才会放行 —— 等它的响应就是互相等。导航成不成功交给
    /// [`Self::wait_ready`]：看主文档有没有加载失败，再看页面状态。
    pub fn navigate(&mut self, session: &str, url: &str) -> Result<()> {
        self.st.obs.nav_failed = None;
        if let Some(s) = self.st.sessions.get_mut(session) {
            s.wait_commit = Some(s.commits + 1);
        }
        self.cdp
            .send(Some(session), "Page.navigate", json!({ "url": url }));
        Ok(())
    }

    /// 等新页面可用：主框架提交过、DOM 解析并执行完脚本（`interactive`）。
    ///
    /// 不等 `complete`：它要等所有图片和统计脚本，任何一个挂起都会把整次签到
    /// 拖到超时。真正需要的按钮由调用方再按自己的时限去找。
    pub fn wait_ready(&mut self, session: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(e) = &self.st.obs.nav_failed {
                bail!("页面打不开: {e}");
            }
            if self.st.obs.gone {
                bail!("浏览器在页面加载完成前退出");
            }
            if let Some(b) = &self.st.obs.blocked {
                bail!("页面被导航守卫拦截: {b}");
            }
            let committed = self
                .st
                .sessions
                .get(session)
                .is_none_or(|s| s.wait_commit.is_none_or(|t| s.commits >= t));
            if committed
                && self
                    .eval(session, "document.readyState", Duration::from_secs(5))
                    .is_ok_and(|v| v == "interactive" || v == "complete")
            {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // 当前地址可能停在带授权码的回调页上，只能以脱敏形式进日志
                bail!(
                    "页面加载超时（当前 {}）",
                    template::redact(&self.session_url(session))
                );
            }
            self.poll(left.min(Duration::from_millis(250)));
        }
    }

    /// 等页面元素出现并返回它的中心点；到期限还没出现返回 `None`。
    pub fn close_popups(&mut self) {
        let popups: Vec<(String, String)> = self
            .st
            .sessions
            .iter()
            .filter(|(_, s)| s.kind == TargetKind::Popup)
            .map(|(sid, s)| (sid.clone(), s.target_id.clone()))
            .collect();
        for (sid, target) in popups {
            self.st.sessions.remove(&sid);
            self.cdp
                .send(None, "Target.closeTarget", json!({ "targetId": target }));
        }
    }
}
