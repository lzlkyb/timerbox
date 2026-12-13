use super::*;

pub(super) struct Request {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) query: HashMap<String, String>,
    pub(super) cookies: HashMap<String, String>,
    pub(super) ua: String,
    /// `Content-Length` 声明的请求体字节数。每个连接的读取靠它划边界：
    /// 少读会把请求体留在连接里，下一条复用这条连接的请求就被污染了。
    pub(super) content_length: usize,
}

impl Request {
    pub(super) fn content_length(&self) -> usize {
        self.content_length
    }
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
    // 这个连接必须是阻塞的。listener 是 nonblocking 的，Windows 上 accept 出来的
    // socket 会继承那个状态 —— 调用方已经把它设回阻塞，这里再兜一次：
    // 非阻塞下第一条 `read` 立刻返回 `WouldBlock`，会被当成「对端没发请求」
    // 而把连接丢掉，浏览器看到的是 `ERR_CONNECTION_RESET`。
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    // 空闲连接超时后关掉，不让线程一直挂着
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    // 跨请求保留的读缓冲：一次 `read` 常常读到不止一条请求的字节，
    // 剩下的必须留给下一轮，不能丢 —— 丢了就是把连接搞坏。
    let mut buf = Vec::new();
    loop {
        let Some(req) = read_request(&mut stream, &mut buf) else {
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

/// 从 `buf` 里消费掉一条完整请求（头 + 请求体），不够就从 `stream` 接着读。
///
/// 请求体必须消费干净，否则会留在连接里。浏览器会复用 keep-alive 连接：
/// 残留的请求体被当成下一条请求的起始行，解析出错误的路径，连接随即被判成坏的。
/// 这正是端到端偶发 `ERR_SOCKET_NOT_CONNECTED` 的来源 —— 单独重跑又好了。
///
/// 消费的边界按 `Content-Length` 算，多读到的字节留在 `buf` 里给下一轮，
/// 一个都不丢。
pub(super) fn read_request(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Request> {
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let req = parse_request(&head);
    let want = req.content_length();
    let body_start = head_end + 4;

    // 头之后的部分可能已经含了全部或部分请求体
    while buf.len() < body_start + want {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    // 精确切掉「头 + 请求体」，剩下的字节属于下一条请求
    let end = (body_start + want).min(buf.len());
    buf.drain(..end);
    Some(req)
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
        content_length: 0,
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
            "content-length" => r.content_length = value.parse().unwrap_or(0),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 在回环上起一条连接，把 `writes` 依次写进去，再调用 `read_request`。
    /// 返回解析出的请求，以及「同一连接里剩下的字节」。
    fn roundtrip(writes: &[&[u8]]) -> (Request, Vec<u8>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let payload: Vec<u8> = writes.concat();
        let writer = std::thread::spawn(move || {
            let mut c = std::net::TcpStream::connect(addr).unwrap();
            c.write_all(&payload).unwrap();
            c.flush().unwrap();
            // 别关连接：读那一侧不该依赖对端关闭来划边界
            std::thread::sleep(Duration::from_millis(300));
        });
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let req = read_request(&mut stream, &mut buf).expect("应读到一条请求");
        writer.join().unwrap();

        let mut rest = Vec::new();
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let mut tmp = [0u8; 1024];
        if let Ok(n) = stream.read(&mut tmp)
            && n > 0
        {
            rest.extend_from_slice(&tmp[..n]);
        }
        rest.extend_from_slice(&buf);
        (req, rest)
    }

    /// POST 的请求体必须被消费掉，不能留在连接里。
    ///
    /// 以前只读到 `\r\n\r\n` 就返回，请求体留在 keep-alive 连接里；浏览器复用时
    /// 那截残留会被当成下一条请求的起始行，路径解析错乱、连接被判坏 ——
    /// 端到端偶发 `ERR_SOCKET_NOT_CONNECTED`，单独重跑又好了。
    #[test]
    fn post_body_is_consumed_not_left_in_the_connection() {
        let body: &[u8] = br#"{"a":1}"#;
        let head = format!(
            "POST /api/checkin HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        // 第二条请求紧跟在请求体之后：读第一条时不能把它一起吃掉
        let next: &[u8] = b"GET /api/user/self HTTP/1.1\r\nHost: x\r\n\r\n";
        let (req, rest) = roundtrip(&[head.as_bytes(), body, next]);
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/checkin");
        assert_eq!(req.content_length(), body.len());
        assert_eq!(
            rest,
            next.to_vec(),
            "请求体没被消费干净，或把下一条请求读进来了"
        );
    }

    /// 头与请求体分两次到达（浏览器常见）：也要拼齐再交出去。
    #[test]
    fn body_split_across_reads_is_reassembled() {
        let body: &[u8] = br#"{"b":2}"#;
        let head = format!(
            "POST /api/checkin HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (req, rest) = roundtrip(&[head.as_bytes(), body]);
        assert_eq!(req.path, "/api/checkin");
        assert_eq!(req.content_length(), body.len());
        assert!(rest.is_empty(), "不该有多余字节: {rest:?}");
    }

    /// GET 没有请求体：行为不变，且不会误消费后面的请求。
    #[test]
    fn get_has_no_body_and_keeps_the_next_request() {
        let next: &[u8] = b"GET /api/user/self HTTP/1.1\r\nHost: x\r\n\r\n";
        let (req, rest) = roundtrip(&[b"GET /login HTTP/1.1\r\nHost: x\r\n\r\n", next]);
        assert_eq!(req.method, "GET");
        assert_eq!(req.content_length(), 0);
        assert_eq!(rest, next.to_vec());
    }
}
