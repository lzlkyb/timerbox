use super::*;

pub(super) struct Request {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) query: HashMap<String, String>,
    pub(super) cookies: HashMap<String, String>,
    pub(super) ua: String,
}

pub(super) struct Response {
    pub(super) status: u16,
    pub(super) content_type: &'static str,
    pub(super) body: String,
    pub(super) set_cookie: Vec<String>,
    pub(super) location: Option<String>,
}

pub(super) fn json(
    status: u16,
    body: impl Into<String>,
    set_cookie: Vec<String>,
) -> Option<Response> {
    Some(Response {
        status,
        content_type: "application/json; charset=utf-8",
        body: body.into(),
        set_cookie,
        location: None,
    })
}

pub(super) fn html(body: String) -> Option<Response> {
    Some(Response {
        status: 200,
        content_type: "text/html; charset=utf-8",
        body,
        set_cookie: Vec::new(),
        location: None,
    })
}

pub(super) fn redirect(location: String, set_cookie: Vec<String>) -> Option<Response> {
    Some(Response {
        status: 302,
        content_type: "text/html; charset=utf-8",
        body: String::new(),
        set_cookie,
        location: Some(location),
    })
}

pub(super) fn serve(mut stream: TcpStream, state: Arc<Mutex<MockState>>) {
    // 空闲连接超时后关掉，不让线程一直挂着
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    loop {
        let Some(req) = read_request(&mut stream) else {
            return;
        };
        let Some(resp) = handle(&state, &req) else {
            // 故障注入：不回响应，直接断开
            let _ = stream.shutdown(Shutdown::Both);
            return;
        };
        if write_response(&mut stream, &resp).is_err() {
            return;
        }
    }
}

pub(super) fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..p]).to_string();
            return Some(parse_request(&head));
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

pub(super) fn parse_request(head: &str) -> Request {
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut it = first.split(' ');
    let method = it.next().unwrap_or_default().to_string();
    let target = it.next().unwrap_or_default();
    let (path, query_str) = target.split_once('?').unwrap_or((target, ""));

    let mut r = Request {
        method,
        path: path.to_string(),
        query: HashMap::new(),
        cookies: HashMap::new(),
        ua: String::new(),
    };
    for kv in query_str.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        r.query.insert(k.to_string(), v.to_string());
    }
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "cookie" => {
                for kv in value.split("; ") {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    r.cookies.insert(k.to_string(), v.to_string());
                }
            }
            "user-agent" => r.ua = value.to_string(),
            _ => {}
        }
    }
    r
}

pub(super) fn write_response(stream: &mut TcpStream, r: &Response) -> std::io::Result<()> {
    let reason = match r.status {
        200 => "OK",
        302 => "Found",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n",
        r.status,
        r.content_type,
        r.body.len()
    );
    for c in &r.set_cookie {
        head.push_str("Set-Cookie: ");
        head.push_str(c);
        head.push_str("\r\n");
    }
    if let Some(loc) = &r.location {
        head.push_str("Location: ");
        head.push_str(loc);
        head.push_str("\r\n");
    }
    head.push_str("Connection: keep-alive\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(r.body.as_bytes())?;
    stream.flush()
}
