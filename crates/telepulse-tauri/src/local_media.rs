//! `local_media`: 仅绑定 `127.0.0.1` 的本地只读 HTTP 206 视频流与缩略图静态资源服务。
//!
//! 为前端 `<video>` 剪辑器与时间轴胶片条提供受 128-bit 进程令牌保护的高性能零拷贝/流式读取。

use axum::{
    body::Body,
    extract::{Path as AxumPath, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::get,
    Router,
};
use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf};
use tokio::net::TcpListener;
use tokio_util::io::ReaderStream;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Debug)]
pub struct RemoteProxyEntry {
    pub url: String,
    pub referer: String,
    pub user_agent: String,
    pub proxy_url: Option<String>,
    pub content_length: Option<u64>,
    pub mime_type: String,
}

#[derive(Clone)]
struct LocalMediaState {
    token: String,
    videos: Arc<RwLock<HashMap<String, PathBuf>>>,
    remotes: Arc<RwLock<HashMap<String, RemoteProxyEntry>>>,
    thumb_root: PathBuf,
}

#[derive(Clone)]
pub struct LocalMediaServer {
    addr: SocketAddr,
    token: String,
    videos: Arc<RwLock<HashMap<String, PathBuf>>>,
    path_to_key: Arc<RwLock<HashMap<PathBuf, String>>>,
    remotes: Arc<RwLock<HashMap<String, RemoteProxyEntry>>>,
    thumb_root: PathBuf,
}

impl LocalMediaServer {
    pub async fn spawn(thumb_root: PathBuf) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(&thumb_root);
        let token = generate_token()?;
        let videos = Arc::new(RwLock::new(HashMap::new()));
        let path_to_key = Arc::new(RwLock::new(HashMap::new()));
        let remotes = Arc::new(RwLock::new(HashMap::new()));

        let state = LocalMediaState {
            token: token.clone(),
            videos: videos.clone(),
            remotes: remotes.clone(),
            thumb_root: thumb_root.clone(),
        };

        let app = Router::new()
            .route(
                "/local/:token/:video_key",
                get(handle_local_get)
                    .head(handle_local_head)
                    .options(handle_options),
            )
            .route(
                "/proxy/:token/:stream_key",
                get(handle_proxy_get)
                    .head(handle_proxy_head)
                    .options(handle_options),
            )
            .route(
                "/thumb/:token/:bucket/:file_name",
                get(handle_thumb_get).options(handle_options),
            )
            .with_state(state);

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("无法绑定本机媒体预览服务端口: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("无法获取媒体预览端口地址: {e}"))?;

        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Ok(Self {
            addr,
            token,
            videos,
            path_to_key,
            remotes,
            thumb_root,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn thumb_root(&self) -> &Path {
        &self.thumb_root
    }

    /// 注册本地视频文件路径并返回仅本机进程内有效的 HTTP 206 流地址
    pub fn register_video(&self, path: PathBuf) -> String {
        {
            let guard = self.path_to_key.read().expect("path_to_key lock");
            if let Some(existing) = guard.get(&path) {
                return format!("http://{}/local/{}/{}", self.addr, self.token, existing);
            }
        }
        let key = format!("v_{}", stable_hash_hex(&path.to_string_lossy()));
        self.videos
            .write()
            .expect("videos lock")
            .insert(key.clone(), path.clone());
        self.path_to_key
            .write()
            .expect("path_to_key lock")
            .insert(path, key.clone());
        format!("http://{}/local/{}/{}", self.addr, self.token, key)
    }

    pub fn thumb_url(&self, bucket: &str, file_name: &str) -> String {
        format!(
            "http://{}/thumb/{}/{}/{}",
            self.addr, self.token, bucket, file_name
        )
    }

    /// 注册外站/公开频道渐进流反向代理，透传 Referer / User-Agent / Range 与代理以供程序内边下边播
    pub fn register_remote_stream(&self, seed: &str, entry: RemoteProxyEntry) -> String {
        let key = format!("r_{}", stable_hash_hex(seed));
        self.remotes
            .write()
            .expect("remotes lock")
            .insert(key.clone(), entry);
        format!("http://{}/proxy/{}/{}", self.addr, self.token, key)
    }
}

pub fn media_bucket_key(media_id: &str) -> String {
    format!("m_{}", stable_hash_hex(media_id))
}

fn stable_hash_hex(input: &str) -> String {
    // FNV-1a 64-bit 摘要，跨运行保持一致以便命中缩略图磁盘缓存
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in input.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn generate_token() -> Result<String, String> {
    let mut raw = [0u8; 16];
    getrandom::getrandom(&mut raw).map_err(|e| format!("无法生成媒体服务安全令牌: {e}"))?;
    let mut hex = String::with_capacity(32);
    for b in raw {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn is_safe_segment(seg: &str) -> bool {
    !seg.is_empty()
        && !seg.contains("..")
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.contains(':')
}

fn detect_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mkv") => "video/x-matroska",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("m4v") | Some("mp4") => "video/mp4",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

const LOCAL_OPEN_ENDED_CHUNK_BYTES: u64 = 8 * 1024 * 1024;

fn parse_range_with_kind(header_val: &str, total: u64) -> Option<(u64, u64, bool)> {
    if total == 0 {
        return None;
    }
    let rest = header_val.trim().strip_prefix("bytes=")?;
    let first = rest.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() {
        // Suffix byte range: bytes=-500
        let suffix = end_s.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1, false));
    }

    let start = start_s.parse::<u64>().ok()?;
    if start >= total {
        return None;
    }
    let is_open_ended = end_s.is_empty();
    let end = if is_open_ended {
        total - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end, is_open_ended))
}

fn parse_range(header_val: &str, total: u64) -> Option<(u64, u64)> {
    parse_range_with_kind(header_val, total).map(|(s, e, _)| (s, e))
}

fn cap_open_ended_local_range(
    start: u64,
    end: u64,
    is_open_ended: bool,
    total: u64,
) -> (u64, u64) {
    if !is_open_ended || total == 0 {
        return (start, end);
    }
    let capped_end = end
        .min(start.saturating_add(LOCAL_OPEN_ENDED_CHUNK_BYTES - 1))
        .min(total - 1);
    (start, capped_end)
}

async fn handle_options() -> Response {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .body(Body::empty())
        .unwrap()
}

async fn handle_local_head(
    AxumPath((token, video_key)): AxumPath<(String, String)>,
    State(state): State<LocalMediaState>,
) -> Response {
    if token != state.token {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(Body::empty())
            .unwrap();
    }
    let Some(path) = state
        .videos
        .read()
        .expect("videos lock")
        .get(&video_key)
        .cloned()
    else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let Ok(meta) = tokio::fs::metadata(&path).await else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .header(header::CONTENT_TYPE, detect_mime(&path))
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .body(Body::empty())
        .unwrap()
}

async fn handle_local_get(
    AxumPath((token, video_key)): AxumPath<(String, String)>,
    headers: HeaderMap,
    State(state): State<LocalMediaState>,
) -> Response {
    if token != state.token {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(Body::empty())
            .unwrap();
    }
    let Some(path) = state
        .videos
        .read()
        .expect("videos lock")
        .get(&video_key)
        .cloned()
    else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let Ok(mut file) = tokio::fs::File::open(&path).await else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let Ok(meta) = file.metadata().await else {
        return Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Body::empty())
            .unwrap();
    };
    let total = meta.len();
    let mime = detect_mime(&path);

    let range_hdr = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    if let Some(raw_range) = range_hdr {
        let Some((start, raw_end, is_open_ended)) = parse_range_with_kind(raw_range, total) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                .body(Body::empty())
                .unwrap();
        };
        let (start, end) = cap_open_ended_local_range(start, raw_end, is_open_ended, total);
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return Response::builder()
                .status(StatusCode::INTERNAL_SERVER_ERROR)
                .body(Body::empty())
                .unwrap();
        }
        let len = end - start + 1;
        let stream = ReaderStream::with_capacity(file.take(len), 64 * 1024);
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "Content-Range, Accept-Ranges, Content-Length",
            )
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, len.to_string())
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total}"),
            )
            .body(Body::from_stream(stream))
            .unwrap();
    }

    let stream = ReaderStream::with_capacity(file, 64 * 1024);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, total.to_string())
        .body(Body::from_stream(stream))
        .unwrap()
}

async fn handle_thumb_get(
    AxumPath((token, bucket, file_name)): AxumPath<(String, String, String)>,
    State(state): State<LocalMediaState>,
) -> Response {
    if token != state.token {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(Body::empty())
            .unwrap();
    }
    if !is_safe_segment(&bucket) || !is_safe_segment(&file_name) {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(Body::empty())
            .unwrap();
    }
    let path = state.thumb_root.join(&bucket).join(&file_name);
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CONTENT_TYPE, detect_mime(&path))
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(bytes))
        .unwrap()
}

struct OwnedChildStream {
    _child: tokio::process::Child,
    stdout: tokio::process::ChildStdout,
}

impl AsyncRead for OwnedChildStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

fn format_curl_proxy(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("socks5://") {
        format!("socks5h://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("socks://") {
        format!("socks5h://{rest}")
    } else {
        trimmed.to_string()
    }
}

async fn handle_proxy_head(
    AxumPath((token, stream_key)): AxumPath<(String, String)>,
    State(state): State<LocalMediaState>,
) -> Response {
    if token != state.token {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(Body::empty())
            .unwrap();
    }
    let Some(entry) = state
        .remotes
        .read()
        .expect("remotes lock")
        .get(&stream_key)
        .cloned()
    else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .header(header::CONTENT_TYPE, entry.mime_type);
    if let Some(len) = entry.content_length.filter(|&n| n > 0) {
        b = b
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, len.to_string());
    }
    b.body(Body::empty()).unwrap()
}

async fn handle_proxy_get(
    AxumPath((token, stream_key)): AxumPath<(String, String)>,
    headers: HeaderMap,
    State(state): State<LocalMediaState>,
) -> Response {
    if token != state.token {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(Body::empty())
            .unwrap();
    }
    let Some(entry) = state
        .remotes
        .read()
        .expect("remotes lock")
        .get(&stream_key)
        .cloned()
    else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };

    let range_hdr = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let mut curl_range: Option<String> = None;
    let mut partial_meta: Option<(u64, u64, u64)> = None;

    if let (Some(raw_range), Some(total)) = (range_hdr, entry.content_length.filter(|&n| n > 0)) {
        let Some((start, parsed_end)) = parse_range(raw_range, total) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                .body(Body::empty())
                .unwrap();
        };
        let end = parsed_end.min(start.saturating_add(8 * 1024 * 1024 - 1));
        curl_range = Some(format!("{start}-{end}"));
        partial_meta = Some((start, end, total));
    }

    let curl_bin = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let mut cmd = tokio::process::Command::new(curl_bin);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args(["-s", "-L", "--no-buffer", "--connect-timeout", "12"]);

    let ua = if entry.user_agent.trim().is_empty() {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    } else {
        entry.user_agent.as_str()
    };
    cmd.arg("-A").arg(ua);
    if !entry.referer.trim().is_empty() {
        cmd.arg("-e").arg(&entry.referer);
    }
    if let Some(ref p) = entry.proxy_url {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            cmd.arg("-x").arg(format_curl_proxy(trimmed));
        }
    }
    if let Some(ref r) = curl_range {
        cmd.arg("-r").arg(r);
    }
    cmd.arg(&entry.url);

    // 桌面优先走 curl（原生 SOCKS5 + Range）；若移动端无 curl 二进制则使用纯 Rust reqwest 流式反代
    if let Ok(mut child) = cmd.spawn() {
        if let Some(stdout) = child.stdout.take() {
            let stream = ReaderStream::with_capacity(
                OwnedChildStream {
                    _child: child,
                    stdout,
                },
                64 * 1024,
            );
            return build_proxy_response(&entry.mime_type, entry.content_length, partial_meta, Body::from_stream(stream));
        }
    }

    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(12))
        .build()
    else {
        return Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::empty())
            .unwrap();
    };
    let mut req = client.get(&entry.url).header("User-Agent", ua);
    if !entry.referer.trim().is_empty() {
        req = req.header("Referer", &entry.referer);
    }
    if let Some(ref r) = curl_range {
        req = req.header("Range", format!("bytes={r}"));
    }
    let Ok(resp) = req.send().await else {
        return Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::empty())
            .unwrap();
    };
    if !resp.status().is_success() {
        return Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::empty())
            .unwrap();
    }
    use futures_util::TryStreamExt;
    let stream = resp
        .bytes_stream()
        .map_err(std::io::Error::other);
    build_proxy_response(&entry.mime_type, entry.content_length, partial_meta, Body::from_stream(stream))
}

fn build_proxy_response(
    mime_type: &str,
    content_length: Option<u64>,
    partial_meta: Option<(u64, u64, u64)>,
    body: Body,
) -> Response {
    if let Some((start, end, total)) = partial_meta {
        let len = end - start + 1;
        return Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "Content-Range, Accept-Ranges, Content-Length",
            )
            .header(header::CONTENT_TYPE, mime_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, len.to_string())
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total}"),
            )
            .body(body)
            .unwrap();
    }

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .header(header::CONTENT_TYPE, mime_type);
    if let Some(total) = content_length.filter(|&n| n > 0) {
        builder = builder
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total.to_string());
    }
    builder.body(body).unwrap()
}

pub async fn extract_cover_frame(input_path: &Path, cache_dir: &Path) -> Result<String, String> {
    if !input_path.exists() {
        return Err(format!("找不到源视频文件: {}", input_path.display()));
    }
    tokio::fs::create_dir_all(cache_dir)
        .await
        .map_err(|e| format!("创建缩略图缓存目录失败: {e}"))?;

    let cover_name = "cover.jpg".to_string();
    let cover_path = cache_dir.join(&cover_name);
    if tokio::fs::metadata(&cover_path)
        .await
        .map(|m| m.len() > 0)
        .unwrap_or(false)
    {
        return Ok(cover_name);
    }

    let mut last_err = String::new();
    for seek in ["1.0", "0.0"] {
        let mut cmd = tokio::process::Command::new("ffmpeg");
        #[cfg(target_os = "windows")]
        cmd.creation_flags(core_ports::proc_guard::CREATE_NO_WINDOW);
        #[cfg(unix)]
        unsafe {
            cmd.pre_exec(core_ports::proc_guard::pre_exec_setpgid);
        }
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", seek, "-i"])
            .arg(input_path)
            .args([
                "-an",
                "-sn",
                "-dn",
                "-frames:v",
                "1",
                "-vf",
                "scale='min(480,iw)':-2",
                "-q:v",
                "4",
            ])
            .arg(&cover_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        match cmd.spawn() {
            Ok(child) => {
                let mut guard = core_ports::proc_guard::ChildTreeGuard::new(child.id());
                match tokio::time::timeout(
                    std::time::Duration::from_secs(12),
                    child.wait_with_output(),
                )
                .await
                {
                    Ok(Ok(out)) => {
                        guard.disarm();
                        if out.status.success()
                            && tokio::fs::metadata(&cover_path)
                                .await
                                .map(|m| m.len() > 0)
                                .unwrap_or(false)
                        {
                            return Ok(cover_name);
                        }
                        last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    }
                    Ok(Err(e)) => {
                        last_err = format!("执行 ffmpeg 失败: {e}");
                    }
                    Err(_) => {
                        last_err = "抽取封面超时".into();
                    }
                }
            }
            Err(e) => {
                last_err = format!("启动 ffmpeg 失败: {e}");
                break;
            }
        }
    }

    Err(if last_err.is_empty() {
        "未能生成视频封面".into()
    } else {
        last_err
    })
}

#[cfg(test)]
mod tests {
    use super::{cap_open_ended_local_range, parse_range, parse_range_with_kind};

    #[test]
    fn open_ended_local_range_is_capped_at_8mb_for_fast_deep_seeks() {
        let total = 1_052_770_304u64;
        let (s, raw_e, open) = parse_range_with_kind("bytes=700000000-", total).unwrap();
        assert!(open);
        let (cs, ce) = cap_open_ended_local_range(s, raw_e, open, total);
        assert_eq!((cs, ce), (700_000_000, 708_388_607));
    }

    #[test]
    fn explicit_and_suffix_local_ranges_stay_exact() {
        let total = 1_052_770_304u64;
        let (s, raw_e, open) = parse_range_with_kind("bytes=0-1023", total).unwrap();
        assert!(!open);
        assert_eq!(cap_open_ended_local_range(s, raw_e, open, total), (0, 1023));
        assert_eq!(parse_range("bytes=-500", 2000), Some((1500, 1999)));
    }
}
