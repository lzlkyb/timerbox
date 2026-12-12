//! 环回专用的最小 WebSocket 客户端（RFC 6455 的文本子集）。
//!
//! 只用来连本机 DevTools 端口（`ws://127.0.0.1:<port>/devtools/browser/<uuid>`）：
//! 不走 TLS、只发文本帧，所以不需要再引一个带 TLS 栈的 WebSocket 依赖。
//! 支持分片消息与 ping/pong，读超时由调用方按次指定。
//!
//! 不校验 `Sec-WebSocket-Accept`：那需要 SHA-1，而对端是本机刚启动的浏览器，
//! 路径里又带一次性 UUID，校验它换不来实际的安全性。

use base64::Engine;
use rand::RngCore;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// 单条消息上限。CDP 响应远小于这个值；设上限是为了对端异常时不无限吃内存。
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// 握手响应头上限
const MAX_HANDSHAKE: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
    Close,
}

#[derive(Debug)]
pub enum WsError {
    Io(std::io::Error),
    /// 到达本次读取的超时，对端没有发来完整消息
    Timeout,
    /// 对端关闭了连接
    Closed,
    Protocol(String),
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "连接错误: {e}"),
            Self::Timeout => write!(f, "等待超时"),
            Self::Closed => write!(f, "连接已关闭"),
            Self::Protocol(m) => write!(f, "协议错误: {m}"),
        }
    }
}

impl From<std::io::Error> for WsError {
    fn from(e: std::io::Error) -> Self {
        // 读超时在 Linux 上是 WouldBlock、在 Windows 上是 TimedOut，两者都表示「没等到」
        if matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ) {
            Self::Timeout
        } else {
            Self::Io(e)
        }
    }
}

pub struct WsClient {
    stream: TcpStream,
    /// 已读入但还没消费的字节（握手剩余 + 未完整的帧）
    buf: Vec<u8>,
}

/// 把 `ws://127.0.0.1:9222/devtools/browser/x` 拆成（主机端口，路径）。
pub fn split_ws_url(url: &str) -> anyhow::Result<(String, String)> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| anyhow::anyhow!("只支持 ws:// 地址: {url}"))?;
    let (host_port, path) = rest
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("地址缺少路径: {url}"))?;
    Ok((host_port.to_string(), format!("/{path}")))
}

impl WsClient {
    pub fn connect(host_port: &str, path: &str, timeout: Duration) -> Result<Self, WsError> {
        let addr = host_port
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| WsError::Protocol(format!("地址无法解析: {host_port}")))?;
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_nodelay(true)?;
        let mut client = Self {
            stream,
            buf: Vec::new(),
        };

        let mut nonce = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut nonce);
        let key = base64::engine::general_purpose::STANDARD.encode(nonce);
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        client.stream.write_all(request.as_bytes())?;

        let head_end = client.read_until_headers()?;
        let head = String::from_utf8_lossy(&client.buf[..head_end]).to_string();
        client.buf.drain(..head_end + 4);
        let status = head.split("\r\n").next().unwrap_or_default();
        // 101 Switching Protocols 才算握手成功
        if !status.contains(" 101 ") {
            return Err(WsError::Protocol(format!("握手失败: {status}")));
        }
        Ok(client)
    }

    /// 读到响应头结束，返回头部长度（不含结尾的空行）。
    fn read_until_headers(&mut self) -> Result<usize, WsError> {
        loop {
            if let Some(p) = find_subslice(&self.buf, b"\r\n\r\n") {
                return Ok(p);
            }
            if self.buf.len() > MAX_HANDSHAKE {
                return Err(WsError::Protocol("握手响应头过大".into()));
            }
            if self.fill(Duration::from_secs(10))? == 0 {
                return Err(WsError::Closed);
            }
        }
    }

    /// 再读一段数据，返回读到的字节数（0 表示对端已关闭）。
    fn fill(&mut self, timeout: Duration) -> Result<usize, WsError> {
        self.stream.set_read_timeout(Some(timeout))?;
        let mut chunk = [0u8; 16 * 1024];
        let n = self.stream.read(&mut chunk)?;
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(n)
    }

    /// 发送一个文本帧。客户端帧必须掩码，掩码密钥每帧随机。
    pub fn send_text(&mut self, text: &str) -> Result<(), WsError> {
        let payload = text.as_bytes();
        let mut frame = vec![0x80 | 0x1]; // FIN + text
        const MASK_BIT: u8 = 0x80;
        match payload.len() {
            n if n < 126 => frame.push(MASK_BIT | n as u8),
            n if n <= u16::MAX as usize => {
                frame.push(MASK_BIT | 126);
                frame.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                frame.push(MASK_BIT | 127);
                frame.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        let mut key = [0u8; 4];
        rand::thread_rng().fill_bytes(&mut key);
        frame.extend_from_slice(&key);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
        self.stream.write_all(&frame)?;
        Ok(())
    }

    fn send_control(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WsError> {
        // 控制帧载荷必须 < 126 字节；掩码密钥用固定值即可
        const KEY: [u8; 4] = [0, 0, 0, 4];
        let mut frame = vec![
            0x80 | opcode,
            0x80 | payload.len() as u8,
            KEY[0],
            KEY[1],
            KEY[2],
            KEY[3],
        ];
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ KEY[i % 4]));
        self.stream.write_all(&frame)?;
        Ok(())
    }

    /// 等待下一条完整消息。控制帧在内部处理掉，不返回给调用方。
    pub fn recv(&mut self, timeout: Duration) -> Result<WsMessage, WsError> {
        let deadline = Instant::now() + timeout;
        let mut fragments: Option<(u8, Vec<u8>)> = None;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(WsError::Timeout);
            }
            let Some(frame) = parse_frame(&self.buf)? else {
                // 缓冲区里还不完整：再读一段。读超时就是对端在期限内没有发完。
                if self.fill(left)? == 0 {
                    return Err(WsError::Closed);
                }
                continue;
            };
            self.buf.drain(..frame.total_len);
            match frame.opcode {
                0x8 => return Ok(WsMessage::Close),
                0x9 => {
                    // ping 必须回 pong，否则浏览器可能直接断开
                    self.send_control(0xA, &frame.payload)?;
                }
                0xA => {}
                0x0 => {
                    let data = fragments
                        .as_mut()
                        .map(|(_, d)| d)
                        .ok_or_else(|| WsError::Protocol("续帧之前没有起始帧".into()))?;
                    data.extend_from_slice(&frame.payload);
                    if data.len() > MAX_MESSAGE {
                        return Err(WsError::Protocol("消息超过大小上限".into()));
                    }
                    if frame.fin {
                        let (op, data) = fragments.take().expect("上面已确认存在");
                        return Ok(decode(op, data));
                    }
                }
                op @ (0x1 | 0x2) => {
                    if frame.fin {
                        return Ok(decode(op, frame.payload));
                    }
                    fragments = Some((op, frame.payload));
                }
                other => return Err(WsError::Protocol(format!("未知帧类型 {other}"))),
            }
        }
    }
}

struct Frame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
    total_len: usize,
}

/// 解析缓冲区开头的一帧；数据不足时返回 `None`。
fn parse_frame(buf: &[u8]) -> Result<Option<Frame>, WsError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let b0 = buf[0];
    let b1 = buf[1];
    let fin = b0 & 0x80 != 0;
    let opcode = b0 & 0x0F;
    let masked = b1 & 0x80 != 0;
    let len7 = b1 & 0x7F;
    let mut offset = 2usize;
    let len = match len7 {
        126 => {
            let Some(bytes) = buf.get(offset..offset + 2) else {
                return Ok(None);
            };
            let n = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
            offset += 2;
            n
        }
        127 => {
            let Some(bytes) = buf.get(offset..offset + 8) else {
                return Ok(None);
            };
            let mut b = [0u8; 8];
            b.copy_from_slice(bytes);
            let n = u64::from_be_bytes(b);
            if n > MAX_MESSAGE as u64 {
                return Err(WsError::Protocol("帧超过大小上限".into()));
            }
            offset += 8;
            n as usize
        }
        n => n as usize,
    };
    let mask_len = if masked { 4 } else { 0 };
    let Some(rest) = buf.get(offset..) else {
        return Ok(None);
    };
    if rest.len() < mask_len + len {
        return Ok(None);
    }
    let key: Option<[u8; 4]> = masked.then(|| {
        let mut k = [0u8; 4];
        k.copy_from_slice(&rest[..4]);
        k
    });
    let body = &rest[mask_len..mask_len + len];
    let payload: Vec<u8> = body
        .iter()
        .enumerate()
        .map(|(i, b)| match key {
            Some(k) => b ^ k[i % 4],
            None => *b,
        })
        .collect();
    Ok(Some(Frame {
        fin,
        opcode,
        payload,
        total_len: offset + mask_len + len,
    }))
}

fn decode(opcode: u8, data: Vec<u8>) -> WsMessage {
    if opcode == 0x2 {
        WsMessage::Binary(data)
    } else {
        WsMessage::Text(String::from_utf8_lossy(&data).to_string())
    }
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests;
