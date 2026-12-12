//! 单连接传输：严格校验 Range、限制包大小、只由主连接写续传缓存。
//!
//! ## 为什么不能直接用 `Update::download`
//!
//! 插件自带的 `download` 只做一件事：从头下到尾。它没有断点续传，也没有「换一个更快的
//! 源接着下」的余地。而 TimerBox 的包同时发布在三个地址上（gh-proxy / Gitee / GitHub），
//! 实测速度差 46 倍（1.69 MB/s 对 36 KB/s 对 3.9 KB/s）。不能换源，就等于让最慢的那个
//! 地址决定用户的等待时间。
//!
//! ## 这里只做一件最容易写错的事
//!
//! **严格校验服务端返回的 `Content-Range`。** 断点续传最典型的 bug 是：请求 `bytes=1000-`，
//! 服务端返回 `bytes=0-999/total`（或干脆忽略 Range 返回 200 整包），而客户端把响应
//! 直接追加到已有的 1000 字节后面 —— 得到的文件长度对了、签名对不上，或者更糟：长度
//! 也错但没人发现，因为验签失败被当成「网络问题」重试，永远修不好。
//!
//! 所以 `resumed_size` 要求三条同时成立：`start == 请求的偏移`、`start <= end`、
//! `end + 1 == total`（即这是最后一段，中间没有空洞）。任何一条不成立就判
//! `InvalidRange`，换源重下，而不是猜。
//!
//! ## 不在这里写盘的两个理由
//!
//! 1. `select!` 取消一个正在 `await` 写盘的 future 会丢掉半次写 —— 文件长度和内存里的
//!    `bytes.len()` 就对不上了，续传缓存从此错位。
//! 2. 竞速时候选连接只是「探速」，不该污染主连接的续传文件。
//!
//! 所以 `next()` 只等网络，`record()` 才落盘，两者分开。

use std::path::Path;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use super::cache::{ID_BYTES, MAX_PACKAGE_BYTES, PackageDownloadError};

/// 一个下载源：已带好 URL/头的请求构造器 + 包身份。
pub struct Source {
    pub request: reqwest::RequestBuilder,
    pub id: [u8; ID_BYTES as usize],
}

/// 一条正在进行的传输。
pub struct Transfer {
    response: reqwest::Response,
    /// 已收到的全部字节（含续传前缀）
    pub bytes: Vec<u8>,
    /// 服务端声明的总长度；未知时为 None
    pub total: Option<u64>,
    /// 本次连接收到的字节数（不含续传前缀），用于算速度
    pub received: u64,
    /// 收到第一个字节的时刻，速度从这里起算（不计 TTFB，否则慢源会显得更慢）
    pub first_byte: Option<Instant>,
    /// 采样结束时刻。竞速时主动暂停读取，这段时间不能算成「网络变慢」。
    pub sample_end: Option<Instant>,
    /// 建连成功的时刻。还没收到首字节时，「停住」从这里起算
    pub opened_at: Instant,
    /// 最后一个字节落下的时刻，用来判定连接是不是已经停住
    pub last_byte: Option<Instant>,
    file: Option<tokio::fs::File>,
    /// 采样到上限后被截断的 chunk 尾巴。接管后才消费，避免截断或重建连接。
    pub held: Option<Vec<u8>>,
}

/// 打开续传缓存并读回已有进度。
///
/// 文件格式：`32 字节 id + 已下载字节`。id 不匹配（换了版本/换了源）就清零重来，
/// 而不是在错的进度上继续追加。
pub async fn open_partial(
    path: &Path,
    id: &[u8; ID_BYTES as usize],
) -> std::io::Result<(tokio::fs::File, Vec<u8>)> {
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .await?;
    let len = file.metadata().await?.len();
    let mut saved = [0u8; ID_BYTES as usize];
    let mut bytes = Vec::new();
    // 长度必须落在 [32, 32+上限] 才可能是有效缓存；其它一律重置
    if (ID_BYTES..=ID_BYTES + MAX_PACKAGE_BYTES).contains(&len)
        && file.read_exact(&mut saved).await.is_ok()
        && saved == *id
    {
        file.read_to_end(&mut bytes).await?;
    } else {
        reset_partial(&mut file, id).await?;
    }
    Ok((file, bytes))
}

async fn reset_partial(
    file: &mut tokio::fs::File,
    id: &[u8; ID_BYTES as usize],
) -> std::io::Result<()> {
    file.set_len(0).await?;
    file.seek(std::io::SeekFrom::Start(0)).await?;
    file.write_all(id).await?;
    file.flush().await
}

/// 解析 `Content-Range: bytes <start>-<end>/<total>`，校验它是我们要的那一段。
///
/// 抽成纯函数是因为这是整个断点续传里唯一「错了也不报错、只会静默产出坏包」的地方，
/// 必须能用单测把每种畸形输入钉住。
fn resumed_size(value: &str, offset: u64) -> Option<u64> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let (start, end, total) = (
        start.parse::<u64>().ok()?,
        end.parse::<u64>().ok()?,
        total.parse::<u64>().ok()?,
    );
    // 三条同时成立：起于我们要的偏移、区间非空、结束于整个文件末尾
    (start == offset && start <= end && end.checked_add(1) == Some(total)).then_some(total)
}

impl Transfer {
    /// 开一条连接。`bytes` 是已有进度；`file` 为 None 时只下不落盘（候选探速用）。
    ///
    /// 候选连接必须传独立的 prefix 且 `file=None`：绝不与主下载共写同一个 `.part`，
    /// 否则两边交错写会把续传文件写坏。
    pub async fn open(
        source: &Source,
        mut bytes: Vec<u8>,
        mut file: Option<tokio::fs::File>,
    ) -> Result<Self, PackageDownloadError> {
        use reqwest::{StatusCode, header};
        // RequestBuilder 里的 GET 没有流式 body，clone 不会失败；
        // 但为了不在下载路径上 panic，这里退化成重建请求。
        let request = || {
            source
                .request
                .try_clone()
                .expect("GET 请求没有流式 body，try_clone 不会失败")
        };
        let offset = bytes.len() as u64;
        let mut response = if offset > 0 {
            request()
                .header(header::RANGE, format!("bytes={offset}-"))
                .send()
                .await?
        } else {
            request().send().await?
        };
        // 416：服务端的文件比我们的进度还短。不先删进度，重发整包请求后再决定。
        if offset > 0 && response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
            response = request().send().await?;
            bytes.clear();
        }
        let response = response.error_for_status()?;
        let total = if response.status() == StatusCode::PARTIAL_CONTENT {
            Some(
                response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| resumed_size(v, bytes.len() as u64))
                    // 范围不对就是坏响应：宁可重下，不能拼出一个错的包
                    .ok_or(PackageDownloadError::InvalidRange)?,
            )
        } else if response.status() == StatusCode::OK {
            // 源忽略了 Range：必须清空前缀按整包算，否则长度会翻倍
            bytes.clear();
            response.content_length()
        } else {
            return Err(PackageDownloadError::InvalidRange);
        };
        if total.is_some_and(|size| size > MAX_PACKAGE_BYTES) {
            return Err(PackageDownloadError::TooLarge);
        }
        // 前缀被清空说明要重下，续传文件也得跟着重置
        if let Some(file) = file.as_mut()
            && bytes.is_empty()
        {
            reset_partial(file, &source.id).await?;
        }
        Ok(Self {
            response,
            bytes,
            total,
            received: 0,
            first_byte: None,
            sample_end: None,
            opened_at: Instant::now(),
            last_byte: None,
            file,
            held: None,
        })
    }

    /// 距离上一个字节过了多久。还没收到首字节时从建连成功算起 ——
    /// 响应头到了却一个包体字节都不来，同样是停住。
    pub fn idle_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.last_byte.unwrap_or(self.opened_at))
    }

    /// 等下一个 chunk。**只等网络，不写盘** —— 被 `select!` 取消不会丢半个磁盘写。
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, PackageDownloadError> {
        if let Some(chunk) = self.held.take() {
            return Ok(Some(chunk));
        }
        Ok(self.response.chunk().await?.map(|b| b.to_vec()))
    }

    /// 收下一个 chunk：校验长度后落盘并记入内存。
    pub async fn record(&mut self, chunk: &[u8]) -> Result<(), PackageDownloadError> {
        let size = self.bytes.len() as u64 + chunk.len() as u64;
        if size > MAX_PACKAGE_BYTES {
            return Err(PackageDownloadError::TooLarge);
        }
        // 超出服务端声明的总长 = 响应有问题（可能被中间人拼接），不能继续
        if self.total.is_some_and(|total| size > total) {
            return Err(PackageDownloadError::InvalidRange);
        }
        if let Some(file) = self.file.as_mut() {
            file.write_all(chunk).await?;
            file.flush().await?;
        }
        if !chunk.is_empty() {
            let now = Instant::now();
            self.first_byte.get_or_insert(now);
            self.last_byte = Some(now);
        }
        self.bytes.extend_from_slice(chunk);
        self.received += chunk.len() as u64;
        Ok(())
    }

    /// 传输结束时的完整性检查：长度必须等于声明的总长。
    pub fn finish(&self) -> Result<(), PackageDownloadError> {
        if self
            .total
            .is_some_and(|total| total != self.bytes.len() as u64)
        {
            return Err(PackageDownloadError::InvalidRange);
        }
        Ok(())
    }

    /// 接管一个候选连接时，把它的内存字节落到续传文件上，之后继续边下边写。
    ///
    /// 调用前主连接必须已经 drop（释放文件句柄），否则 Windows 上打开同名文件会被拒。
    pub async fn persist(&mut self, path: &Path, id: &[u8; ID_BYTES as usize]) {
        self.file = None;
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(path)
                .await?;
            file.write_all(id).await?;
            file.write_all(&self.bytes).await?;
            file.flush().await?;
            Ok::<_, std::io::Error>(file)
        }
        .await;
        match result {
            Ok(file) => self.file = Some(file),
            // 落盘失败不影响本次下载：继续用内存收完，只是丢了续传能力
            Err(error) => log::warn!("[Update] 无法保存接管后的续传进度: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::resumed_size;

    #[test]
    fn accepts_exactly_the_requested_range() {
        // 请求偏移 1000，服务端确认给了 1000..末尾
        assert_eq!(resumed_size("bytes 1000-1999/2000", 1000), Some(2000));
        assert_eq!(resumed_size("bytes 0-1999/2000", 0), Some(2000));
    }

    #[test]
    fn rejects_a_range_that_starts_somewhere_else() {
        // 最危险的形态：服务端忽略 Range 回了整包。若接受，包体会多出 1000 字节前缀。
        assert_eq!(resumed_size("bytes 0-1999/2000", 1000), None);
        assert_eq!(resumed_size("bytes 500-1999/2000", 1000), None);
    }

    #[test]
    fn rejects_a_range_that_does_not_end_at_eof() {
        // 中间留空洞会导致最终长度正确但内容是错的 —— 只能靠验签发现，代价太大
        assert_eq!(resumed_size("bytes 1000-1499/2000", 1000), None);
    }

    #[test]
    fn rejects_malformed_headers_without_panicking() {
        for raw in [
            "",
            "bytes",
            "bytes 1000-",
            "bytes 1000-1999",
            "bytes 1000-1999/",
            "items 1000-1999/2000",
            "bytes a-1999/2000",
            "bytes 1000-1999/xyz",
            // end+1 溢出 u64：必须是 None 而不是 panic
            "bytes 0-18446744073709551615/18446744073709551615",
        ] {
            assert_eq!(resumed_size(raw, 0), None, "应拒绝: {raw:?}");
        }
    }

    #[test]
    fn accepts_single_byte_range() {
        assert_eq!(resumed_size("bytes 1999-1999/2000", 1999), Some(2000));
    }
}
