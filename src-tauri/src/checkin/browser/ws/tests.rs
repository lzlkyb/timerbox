use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;

/// 测试服务端：完成握手，按脚本逐帧下发，最后读回客户端发来的一帧文本。
fn serve(script: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let mut head = String::new();
        while reader.read_line(&mut line).unwrap() > 0 {
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
            line.clear();
        }
        assert!(head.contains("GET /devtools/browser/x HTTP/1.1"), "{head}");
        assert!(head.contains("Sec-WebSocket-Version: 13"));
        assert!(head.contains("Sec-WebSocket-Key: "));
        writer
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                      Connection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\n\r\n",
            )
            .unwrap();
        for frame in script {
            writer.write_all(&frame).unwrap();
        }
        // 读客户端发来的帧，直到读到一条文本。控制帧（对 ping 的 pong 等）跳过。
        // 长度字段三档都要认：客户端发大消息时用的是 16 位或 64 位长度。
        loop {
            let mut hdr = [0u8; 2];
            reader.read_exact(&mut hdr).unwrap();
            let opcode = hdr[0] & 0x0F;
            assert_eq!(hdr[1] & 0x80, 0x80, "客户端帧必须掩码");
            let len = match hdr[1] & 0x7F {
                n @ 0..=125 => usize::from(n),
                126 => {
                    let mut b = [0u8; 2];
                    reader.read_exact(&mut b).unwrap();
                    usize::from(u16::from_be_bytes(b))
                }
                _ => {
                    let mut b = [0u8; 8];
                    reader.read_exact(&mut b).unwrap();
                    u64::from_be_bytes(b) as usize
                }
            };
            let mut key = [0u8; 4];
            reader.read_exact(&mut key).unwrap();
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            if opcode != 0x1 {
                continue;
            }
            let text: Vec<u8> = body
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ key[i % 4])
                .collect();
            break String::from_utf8(text).unwrap();
        }
    });
    (addr, handle)
}

fn server_text(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut f = vec![0x81];
    if b.len() < 126 {
        f.push(b.len() as u8);
    } else if b.len() <= u16::MAX as usize {
        f.push(126);
        f.extend_from_slice(&(b.len() as u16).to_be_bytes());
    } else {
        f.push(127);
        f.extend_from_slice(&(b.len() as u64).to_be_bytes());
    }
    f.extend_from_slice(b);
    f
}

fn server_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![
        if fin { 0x80 | opcode } else { opcode },
        payload.len() as u8,
    ];
    f.extend_from_slice(payload);
    f
}

fn connect(addr: &str) -> WsClient {
    WsClient::connect(addr, "/devtools/browser/x", Duration::from_secs(5)).unwrap()
}

#[test]
fn handshake_ping_and_fragmented_message() {
    let script = vec![
        server_frame(true, 0x9, b"hb"),             // ping，客户端应回 pong
        server_frame(false, 0x1, b"{\"id\":1,"),    // 分片：起始帧
        server_frame(true, 0x0, b"\"result\":{}}"), // 续帧
        server_text("second"),
    ];
    let (addr, handle) = serve(script);
    let mut c = connect(&addr);

    assert_eq!(
        c.recv(Duration::from_secs(5)).unwrap(),
        WsMessage::Text("{\"id\":1,\"result\":{}}".into())
    );
    assert_eq!(
        c.recv(Duration::from_secs(5)).unwrap(),
        WsMessage::Text("second".into())
    );
    c.send_text("ping-from-client").unwrap();
    assert_eq!(handle.join().unwrap(), "ping-from-client");
}

#[test]
fn recv_times_out_instead_of_blocking() {
    let (addr, handle) = serve(vec![]);
    let mut c = connect(&addr);
    let started = Instant::now();
    assert!(
        matches!(c.recv(Duration::from_millis(300)), Err(WsError::Timeout)),
        "期限内没有消息应返回超时"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    c.send_text("done").unwrap();
    handle.join().unwrap();
}

#[test]
fn close_frame_is_reported() {
    let (addr, handle) = serve(vec![server_frame(true, 0x8, b"")]);
    let mut c = connect(&addr);
    assert_eq!(c.recv(Duration::from_secs(5)).unwrap(), WsMessage::Close);
    c.send_text("x").unwrap();
    handle.join().unwrap();
}

/// 长度字段的三档：7 位、16 位、64 位。
#[test]
fn payload_lengths_cover_all_three_encodings() {
    for (payload, marker) in [
        ("x".repeat(125), 125u8),
        ("x".repeat(126), 126),
        ("x".repeat(65_535), 126),
        ("x".repeat(70_000), 127),
    ] {
        let (addr, handle) = serve(vec![server_text(&payload)]);
        let mut c = connect(&addr);
        match c.recv(Duration::from_secs(5)).unwrap() {
            WsMessage::Text(t) => assert_eq!(t.len(), payload.len()),
            other => panic!("期望文本帧，得到 {other:?}"),
        }
        // 客户端发送方向同样按三档编码
        c.send_text(&payload).unwrap();
        assert_eq!(
            handle.join().unwrap().len(),
            payload.len(),
            "marker {marker}"
        );
    }
}

#[test]
fn bad_handshake_is_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = std::io::Read::read(&mut s, &mut buf);
        s.write_all(b"HTTP/1.1 404 Not Found\r\n\r\n").unwrap();
    });
    let r = WsClient::connect(&addr, "/x", Duration::from_secs(5));
    assert!(matches!(r, Err(WsError::Protocol(_))), "非 101 应拒绝");
}

#[test]
fn ws_url_is_split_into_host_and_path() {
    let (h, p) = split_ws_url("ws://127.0.0.1:9222/devtools/browser/abc").unwrap();
    assert_eq!(h, "127.0.0.1:9222");
    assert_eq!(p, "/devtools/browser/abc");
    assert!(split_ws_url("wss://example.com/x").is_err());
}
