//! HLS 分片并行预取。
//!
//! 背景：m3u8 只是索引，真正的时间全花在「一个一个把分片 GET 下来」。
//! ffmpeg 的 hls demuxer 默认串行拉分片：一部 45 分钟的剧集通常 1000+ 个 2~4 秒分片，
//! 每个分片即使只要 80~150ms，串行也要两三分钟，而这部分耗时几乎与文件大小无关，
//! 全是网络往返的延迟。
//!
//! 这里在交给 ffmpeg 之前，先把分片**并发**下载到本地临时目录（默认 12 路），
//! 再把 playlist 改写成指向本地文件，让 ffmpeg 只做 `-c copy` 重封装：
//! - 下载阶段耗时约降到 1/8（瓶颈从「往返次数」变成「带宽」）；
//! - ffmpeg 读本地文件，不再受源站限速/抖动影响；
//! - 进度可以按「已完成分片数」精确上报，比 out_time 更平滑。
//!
//! 兼容性策略：只处理最常见的结构（普通分片 + 可选 AES-128 加密 + DISCONTINUITY）。
//! 遇到 `#EXT-X-MAP`（fMP4 初始化段）、`#EXT-X-BYTERANGE`（分片区间请求）等复杂情形
//! 直接返回 `Unsupported`，调用方回退到原来的「ffmpeg 直接拉远程 m3u8」路径，行为不变。

use futures::stream::{self, StreamExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use url::Url;

/// 默认并发路数。多数 CDN 单 IP 有速率限制，12 路在延迟较高的源站上仍能明显
/// 缩短分片总耗时，又不至于一上来就触发 429/403。
pub const DEFAULT_CONCURRENCY: usize = 12;
/// 单个分片的下载尝试次数（含首次）。
const SEGMENT_ATTEMPTS: usize = 4;

#[derive(Debug)]
pub enum PrefetchError {
    /// 结构不受支持（有 EXT-X-MAP / BYTERANGE 等），调用方应回退
    Unsupported(String),
    /// 网络或内容错误
    Fetch(String),
    /// 本地文件写入错误
    Io(String),
}

impl std::fmt::Display for PrefetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrefetchError::Unsupported(m) => write!(f, "不支持预取: {}", m),
            PrefetchError::Fetch(m) => write!(f, "拉取分片失败: {}", m),
            PrefetchError::Io(m) => write!(f, "写入本地文件失败: {}", m),
        }
    }
}

impl std::error::Error for PrefetchError {}

pub struct PrefetchResult {
    /// 改写后的本地 playlist 路径
    pub playlist: PathBuf,
    /// 由 EXTINF 求和得到的总时长（秒），0 表示未知
    pub duration: f64,
    /// 分片数
    pub segments: usize,
}

pub struct Segment {
    /// 本地文件名（与 playlist 同目录）
    pub name: String,
    pub url: Url,
}

/// 把 media playlist 改写成「分片指向本地文件名」的版本。
///
/// 纯函数，便于单测。返回改写后的文本与待下载分片列表。
pub fn rewrite_playlist(text: &str, base: &Url) -> Result<(String, Vec<Segment>), PrefetchError> {
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(PrefetchError::Unsupported(
            "内容不是 m3u8（缺少 #EXTM3U）".to_string(),
        ));
    }
    // master playlist 交给调用方先解析出具体清晰度的子列表
    if text.contains("#EXT-X-STREAM-INF") {
        return Err(PrefetchError::Unsupported(
            "这是 master playlist，需要先选清晰度".to_string(),
        ));
    }
    if text.contains("#EXT-X-MAP") {
        return Err(PrefetchError::Unsupported(
            "含 #EXT-X-MAP（fMP4 初始化段），交由 ffmpeg 直连处理".to_string(),
        ));
    }
    if text.contains("#EXT-X-BYTERANGE") {
        return Err(PrefetchError::Unsupported(
            "含 #EXT-X-BYTERANGE（区间请求），交由 ffmpeg 直连处理".to_string(),
        ));
    }

    let mut out = String::with_capacity(text.len());
    let mut segments: Vec<Segment> = Vec::new();
    let mut index = 0usize;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            out.push('\n');
            continue;
        }
        if line.starts_with("#EXT-X-KEY") {
            // 加密流：把 key 的 URI 补成绝对地址，ffmpeg 读本地 playlist 时才找得到
            out.push_str(&absolutize_key_uri(line, base).unwrap_or_else(|| line.to_string()));
            out.push('\n');
            continue;
        }
        if line.starts_with('#') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        // 分片行：绝对化后换成顺序命名的本地文件名
        let url = base
            .join(line)
            .map_err(|e| PrefetchError::Unsupported(format!("分片地址无法解析: {}", e)))?;
        let name = segment_file_name(index, &url);
        out.push_str(&name);
        out.push('\n');
        segments.push(Segment { name, url });
        index += 1;
    }

    if segments.is_empty() {
        return Err(PrefetchError::Unsupported("playlist 中没有分片".to_string()));
    }
    Ok((out, segments))
}

/// 把 `#EXT-X-KEY:...,URI="xxx"` 里的 URI 解析成绝对地址。
fn absolutize_key_uri(line: &str, base: &Url) -> Option<String> {
    let start = line.find("URI=\"")? + 5;
    let rest = &line[start..];
    let end = rest.find('"')?;
    let uri = &rest[..end];
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return Some(line.to_string());
    }
    let abs = base.join(uri).ok()?;
    let mut out = String::with_capacity(line.len() + abs.as_str().len());
    out.push_str(&line[..start]);
    out.push_str(abs.as_str());
    out.push_str(&line[start + end..]);
    Some(out)
}

/// 分片本地文件名：顺序编号 + 原后缀（后缀决定 ffmpeg 用什么 demuxer）。
fn segment_file_name(index: usize, url: &Url) -> String {
    let ext = url
        .path()
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| {
            matches!(
                e.as_str(),
                "ts" | "m4s" | "mp4" | "aac" | "m4a" | "m4v" | "mp3" | "key"
            )
        })
        .unwrap_or_else(|| "ts".to_string());
    format!("seg_{:05}.{}", index, ext)
}

/// 从 playlist 文本累加 EXTINF，得到总时长（秒）。
pub fn playlist_duration(text: &str) -> f64 {
    let mut total = 0.0;
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("#EXTINF:") {
            let num = rest.split(',').next().unwrap_or("").trim();
            if let Ok(v) = num.parse::<f64>() {
                if v > 0.0 && v.is_finite() {
                    total += v;
                }
            }
        }
    }
    total
}

#[derive(Clone)]
struct FetchCtx<'a> {
    client: &'a reqwest::Client,
    referer: Option<String>,
    origin: Option<String>,
    user_agent: Option<String>,
}

impl<'a> FetchCtx<'a> {
    fn request(&self, url: &Url) -> reqwest::RequestBuilder {
        let mut req = self.client.get(url.as_str());
        if let Some(r) = self.referer.as_deref() {
            req = req.header("Referer", r);
        }
        // 部分源站校验 Origin，跟 Referer 一起带上能少踩 403
        if let Some(o) = self.origin.as_deref() {
            req = req.header("Origin", o);
        }
        if let Some(ua) = self.user_agent.as_deref() {
            req = req.header("User-Agent", ua);
        }
        req
    }
}

async fn fetch_text(ctx: &FetchCtx<'_>, url: &Url) -> Result<String, PrefetchError> {
    let resp = ctx
        .request(url)
        .send()
        .await
        .map_err(|e| PrefetchError::Fetch(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(PrefetchError::Fetch(format!(
            "HTTP {} ({})",
            resp.status().as_u16(),
            url
        )));
    }
    resp.text()
        .await
        .map_err(|e| PrefetchError::Fetch(e.to_string()))
}

/// 从 master playlist 里取第一个清晰度的子 playlist 地址。
fn first_variant(master: &str, base: &Url) -> Option<Url> {
    let mut lines = master.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim().starts_with("#EXT-X-STREAM-INF") {
            for next in lines.by_ref() {
                let t = next.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                return base.join(t).ok();
            }
        }
    }
    None
}

/// 并行下载全部分片并生成可直接喂给 ffmpeg 的本地 playlist。
///
/// `on_progress` 以「已完成分片 / 总数」的百分比回调（0-100）。
pub async fn prefetch_hls(
    client: &reqwest::Client,
    playlist_url: &Url,
    referer: Option<&str>,
    user_agent: Option<&str>,
    work_dir: &Path,
    concurrency: usize,
    on_progress: Arc<dyn Fn(u8) + Send + Sync>,
) -> Result<PrefetchResult, PrefetchError> {
    let origin = referer.and_then(|r| Url::parse(r).ok()).map(|u| {
        let mut o = String::from(u.scheme());
        o.push_str("://");
        o.push_str(u.host_str().unwrap_or(""));
        if let Some(p) = u.port() {
            o.push_str(&format!(":{}", p));
        }
        o
    });
    let ctx = FetchCtx {
        client,
        referer: referer.map(|s| s.to_string()),
        origin,
        user_agent: user_agent.map(|s| s.to_string()),
    };

    // 1) 拉 playlist 文本；master 则跟随到第一个清晰度
    let master_text = fetch_text(&ctx, playlist_url).await?;
    let (media_text, media_base) = if master_text.contains("#EXT-X-STREAM-INF") {
        let variant = first_variant(&master_text, playlist_url)
            .ok_or_else(|| PrefetchError::Unsupported("master 中没有清晰度条目".to_string()))?;
        let text = fetch_text(&ctx, &variant).await?;
        (text, variant)
    } else {
        (master_text, playlist_url.clone())
    };

    // 2) 改写 playlist
    let (rewritten, segments) = rewrite_playlist(&media_text, &media_base)?;
    let duration = playlist_duration(&media_text);

    tokio::fs::create_dir_all(work_dir)
        .await
        .map_err(|e| PrefetchError::Io(e.to_string()))?;

    let total = segments.len();
    let done = Arc::new(AtomicUsize::new(0));
    let concurrency = concurrency.max(1).min(32);
    let progress = on_progress.clone();
    let seg_dir = work_dir.to_path_buf();

    let results: Vec<Result<(), PrefetchError>> = stream::iter(
        segments
            .iter()
            .map(|seg| {
                let ctx = ctx.clone();
                let url = seg.url.clone();
                let path = seg_dir.join(&seg.name);
                let done = done.clone();
                let progress = progress.clone();
                async move {
                    let mut last_err = String::new();
                    for attempt in 0..SEGMENT_ATTEMPTS {
                        match download_segment(&ctx, &url, &path).await {
                            Ok(()) => {
                                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                                if total > 0 {
                                    let pct = ((n as f64) / (total as f64) * 100.0).round() as u8;
                                    progress(pct.min(100));
                                }
                                return Ok(());
                            }
                            Err(e) => {
                                last_err = e.to_string();
                        if attempt + 1 < SEGMENT_ATTEMPTS {
                            // 指数退避 250 / 500 / 1000ms：瞬时抖动时给源站恢复时间，
                            // 也避免单分片失败把整个任务打回「ffmpeg 串行直连」慢路径。
                            tokio::time::sleep(std::time::Duration::from_millis(
                                250 * (1u64 << attempt),
                            ))
                            .await;
                        }
                            }
                        }
                    }
                    Err(PrefetchError::Fetch(format!("{} ({})", last_err, url)))
                }
            })
            .collect::<Vec<_>>(),
    )
    .buffer_unordered(concurrency)
    .collect()
    .await;

    for r in results {
        r?;
    }

    // 3) 落盘 playlist
    let playlist_path = work_dir.join("index.m3u8");
    tokio::fs::write(&playlist_path, rewritten.as_bytes())
        .await
        .map_err(|e| PrefetchError::Io(e.to_string()))?;

    Ok(PrefetchResult {
        playlist: playlist_path,
        duration,
        segments: total,
    })
}

/// 单个分片：流式写盘，避免整段读进内存。
async fn download_segment(ctx: &FetchCtx<'_>, url: &Url, path: &Path) -> Result<(), PrefetchError> {
    use tokio::io::{AsyncWriteExt, BufWriter};

    let resp = ctx
        .request(url)
        .send()
        .await
        .map_err(|e| PrefetchError::Fetch(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(PrefetchError::Fetch(format!(
            "HTTP {}",
            resp.status().as_u16()
        )));
    }
    let file = tokio::fs::File::create(path)
        .await
        .map_err(|e| PrefetchError::Io(e.to_string()))?;
    // 网络分片通常按 8~64KB 小块到达；加 256KB 缓冲减少小写入次数。
    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| PrefetchError::Fetch(e.to_string()))?;
        writer
            .write_all(&chunk)
            .await
            .map_err(|e| PrefetchError::Io(e.to_string()))?;
    }
    writer
        .flush()
        .await
        .map_err(|e| PrefetchError::Io(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example.com/video/ep1/index.m3u8").unwrap()
    }

    #[test]
    fn rewrite_relative_segments_to_local_names() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg1.ts\n#EXTINF:4.0,\nsub/seg2.ts\n#EXT-X-ENDLIST\n";
        let (out, segs) = rewrite_playlist(text, &base()).unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].url.as_str(), "https://cdn.example.com/video/ep1/seg1.ts");
        assert_eq!(segs[1].url.as_str(), "https://cdn.example.com/video/ep1/sub/seg2.ts");
        assert!(out.contains("seg_00000.ts"));
        assert!(out.contains("seg_00001.ts"));
        assert!(!out.contains("sub/seg2.ts"));
        assert!(out.contains("#EXT-X-ENDLIST"));
    }

    #[test]
    fn rewrite_keeps_tags_and_duration() {
        let text = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-DISCONTINUITY\n#EXTINF:2.5,\na.ts\n#EXTINF:1.5,\nb.ts\n";
        let (out, _) = rewrite_playlist(text, &base()).unwrap();
        assert!(out.contains("#EXT-X-VERSION:3"));
        assert!(out.contains("#EXT-X-DISCONTINUITY"));
        assert!((playlist_duration(text) - 4.0).abs() < 1e-6);
    }

    #[test]
    fn rewrite_absolutizes_key_uri() {
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",IV=0x00\n#EXTINF:4,\na.ts\n";
        let (out, _) = rewrite_playlist(text, &base()).unwrap();
        assert!(
            out.contains("URI=\"https://cdn.example.com/video/ep1/key.bin\""),
            "{}",
            out
        );
        // 已加密的分片本身仍然要下载（密文分片）
        assert!(out.contains("seg_00000.ts"));
    }

    #[test]
    fn rewrite_rejects_unsupported_shapes() {
        let fmp4 = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4,\na.m4s\n";
        assert!(matches!(
            rewrite_playlist(fmp4, &base()),
            Err(PrefetchError::Unsupported(_))
        ));
        let byterange = "#EXTM3U\n#EXTINF:4,\n#EXT-X-BYTERANGE:100@0\na.ts\n";
        assert!(matches!(
            rewrite_playlist(byterange, &base()),
            Err(PrefetchError::Unsupported(_))
        ));
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000\n720p.m3u8\n";
        assert!(matches!(
            rewrite_playlist(master, &base()),
            Err(PrefetchError::Unsupported(_))
        ));
        assert!(matches!(
            rewrite_playlist("<html>404</html>", &base()),
            Err(PrefetchError::Unsupported(_))
        ));
    }

    #[test]
    fn segment_name_keeps_known_extension() {
        let u = Url::parse("https://x/y/a.m4s?token=1").unwrap();
        assert_eq!(segment_file_name(7, &u), "seg_00007.m4s");
        let u2 = Url::parse("https://x/y/a").unwrap();
        assert_eq!(segment_file_name(0, &u2), "seg_00000.ts");
        let u3 = Url::parse("https://x/y/a.php?f=1").unwrap();
        assert_eq!(segment_file_name(3, &u3), "seg_00003.ts");
    }

    #[test]
    fn first_variant_picks_first_stream() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=9000\nhigh/index.m3u8\n";
        let u = first_variant(master, &base()).unwrap();
        assert_eq!(u.as_str(), "https://cdn.example.com/video/ep1/low/index.m3u8");
    }
}
