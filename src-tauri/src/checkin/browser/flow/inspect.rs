use super::*;

impl<'a> Flow<'a> {
    pub fn locate(
        &mut self,
        session: &str,
        finder: &str,
        timeout: Duration,
    ) -> Result<Option<Point>> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.st.obs.gone {
                bail!("浏览器已退出");
            }
            if let Ok(Value::Object(pt)) = self.eval(session, finder, Duration::from_secs(5))
                && let (Some(x), Some(y)) = (pt["x"].as_f64(), pt["y"].as_f64())
            {
                return Ok(Some(Point { x, y }));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            self.poll(Duration::from_millis(200));
        }
    }

    /// 在指定位置发出真实的鼠标点击。
    ///
    /// 必须用输入事件而不是脚本里的 `element.click()`：`window.open` 需要
    /// 「用户手势」，脚本点击不算，弹窗会被浏览器的弹窗拦截器挡掉。
    pub fn click_at(&mut self, session: &str, point: Point) -> Result<()> {
        for (kind, extra) in [
            ("mouseMoved", json!({})),
            ("mousePressed", json!({ "button": "left", "clickCount": 1 })),
            (
                "mouseReleased",
                json!({ "button": "left", "clickCount": 1 }),
            ),
        ] {
            let mut params = json!({ "type": kind, "x": point.x, "y": point.y });
            for (k, v) in extra.as_object().expect("上面构造的是对象") {
                params[k] = v.clone();
            }
            self.call(
                Some(session),
                "Input.dispatchMouseEvent",
                params,
                Duration::from_secs(5),
            )?;
        }
        Ok(())
    }

    /// 等待元素出现并点击；到期限还没出现返回 [`Click::NotFound`]。
    pub fn click(&mut self, session: &str, finder: &str, timeout: Duration) -> Result<Click> {
        match self.locate(session, finder, timeout)? {
            Some(point) => {
                self.click_at(session, point)?;
                Ok(Click::Clicked)
            }
            None => Ok(Click::NotFound),
        }
    }

    /// 第一条成功完成且命中指定前缀的接口请求。
    /// 命中指定前缀、且拿到了响应的请求。同一个接口被调用多次时以**最后一次**为准：
    /// 前一次被站点限流、页面自己又重试成功时，结论该跟着成功的那一次走。
    pub fn hit(&self, api: &str) -> Option<&ApiHit> {
        last_hit(&self.st.obs.hits, api, None)
    }

    pub fn pending_api(&self, api: &str) -> bool {
        self.st
            .sessions
            .values()
            .any(|s| s.pending.values().any(|p| p.api == api))
    }

    pub fn login_pending(&self, callback: &str) -> bool {
        self.pending_api(callback)
            || self.pending_api("/api/oauth/state")
            || self.st.sessions.values().any(|s| !s.docs.is_empty())
    }

    /// 命中指定前缀的请求是否在网络层失败过（连接被重置、被拦截等）。
    /// 回执请求已经发出并且失败了，就不必再等到超时。
    pub fn hit_failed(&self, api: &str) -> bool {
        failed_hits(&self.st.obs.hits, api, None)
    }

    /// 只要 POST 的回执。签到动作与签到状态查询常常是同一个路径（New API 一族），
    /// 签到前那次 GET 不能当成「这次签到了」的证据。
    pub fn hit_post(&self, api: &str) -> Option<&ApiHit> {
        last_hit(&self.st.obs.hits, api, Some("POST"))
    }

    /// 只认 POST 的失败：状态查询失败是另一回事，不该被当成「签到请求失败」。
    pub fn hit_failed_post(&self, api: &str) -> bool {
        failed_hits(&self.st.obs.hits, api, Some("POST"))
    }

    pub fn read_body(&mut self, hit: &ApiHit) -> Result<Value> {
        let mut last_err = None;
        // 响应体偶尔在 loadingFinished 之后才可读，稍等重试两次
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            match self.call(
                Some(&hit.session),
                "Network.getResponseBody",
                json!({ "requestId": hit.request_id }),
                Duration::from_secs(10),
            ) {
                Ok(v) => {
                    let body = v["body"].as_str().unwrap_or_default();
                    return serde_json::from_str(body)
                        .map_err(|e| anyhow!("接口 {} 的响应不是 JSON: {e}", hit.api));
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("接口 {} 的响应读不到", hit.api)))
    }

    /// 读取 `urls` 上适用的全部 Cookie（CDP `Network.getCookies`），会话 Cookie 也在内。
    ///
    /// 只读，不改 Cookie 表。返回的是浏览器给的原始条目（`name`、`value`、`domain`、
    /// `expires`…）。**`value` 就是登录会话本身**：调用方不得把它写进日志或任何落盘的东西。
    pub fn cookies(&mut self, session: &str, urls: &[String]) -> Result<Vec<Value>> {
        let res = self.call(
            Some(session),
            "Network.getCookies",
            json!({ "urls": urls }),
            Duration::from_secs(10),
        )?;
        Ok(res["cookies"].as_array().cloned().unwrap_or_default())
    }

    /// 关掉流程中开出的弹窗。
    pub fn diagnostics(&self) -> Value {
        json!({
            "nav": self.st.obs.nav,
            "blocked": self.st.obs.blocked,
            "interactive": self.st.obs.interactive.as_ref().map(|i| {
                format!("{} ({}{})", i.method, i.host, i.path)
            }),
            "final": self.st.sessions.values().map(|s| template::redact(&s.url)).collect::<Vec<_>>(),
        })
    }
}
