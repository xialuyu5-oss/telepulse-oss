//! `core-stream-bridge`: 仅监听本机 `127.0.0.1` 的 HTTP 206 Partial Content 分片流桥接器。
//!
//! 将 Telegram 无直链的二进制分片映射为标准 `Accept-Ranges: bytes` 流，支撑 ExoPlayer、
//! AVPlayer、LGPL libmpv 与桌面播放器实现秒开起播、任意拖拽进度条与边下边播。

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::get,
    Router,
};
use core_ports::{ByteRange, MediaId, PortError, StreamSessionPort};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

/// 单次 HTTP Range 响应最大分片上限（2 MB），防止超大单次响应拉高瞬时堆内存
const MAX_SINGLE_RESPONSE_CHUNK: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
struct BridgeState {
    session_token: String,
    session_port: Arc<dyn StreamSessionPort>,
}

#[derive(Clone)]
pub struct LocalLoopbackBridge {
    addr: SocketAddr,
    session_token: String,
}

impl LocalLoopbackBridge {
    /// 启动绑定在 `127.0.0.1:<随机空闲端口>` 的本机流式桥接服务
    pub async fn spawn(session_port: Arc<dyn StreamSessionPort>) -> Result<Self, String> {
        let session_token = generate_session_token()?;
        let state = BridgeState {
            session_token: session_token.clone(),
            session_port,
        };

        let app = Router::new()
            .route(
                "/stream/:token/:media_id",
                get(handle_stream_get)
                    .head(handle_stream_head)
                    .options(handle_stream_options),
            )
            .with_state(state);

        // 安全基线：仅绑定 127.0.0.1 本机环回网卡，绝不暴露至局域网
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("无法绑定本机环回流端口: {e}"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("无法获取环回端口地址: {e}"))?;

        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Ok(Self {
            addr,
            session_token,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// 构造带一次性进程级会话令牌的本机播放 URL
    pub fn stream_url_for(&self, media_id: &MediaId) -> String {
        format!(
            "http://{}/stream/{}/{}",
            self.addr, self.session_token, media_id.0
        )
    }
}

fn generate_session_token() -> Result<String, String> {
    let mut raw = [0u8; 16];
    getrandom::getrandom(&mut raw).map_err(|e| format!("无法生成安全随机令牌: {e}"))?;
    let mut hex = String::with_capacity(32);
    for b in raw {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// 兼容既有公开签名：解析标准 `bytes=start-[end]` 请求头。
#[allow(dead_code)]
pub fn parse_http_range_header(header_val: &str) -> Option<ByteRange> {
    let rest = header_val.trim().strip_prefix("bytes=")?;
    // 取第一个区间
    let first = rest.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end_inclusive = if end_s.trim().is_empty() {
        None
    } else {
        Some(end_s.trim().parse::<u64>().ok()?)
    };
    Some(ByteRange {
        start,
        end_inclusive,
    })
}

/// 完整 RFC 7233 Range 解析（含 `bytes=start-[end]` 与后缀区间 `bytes=-N`）。
pub fn parse_http_range_for_total(header_val: &str, total_size: u64) -> Option<(u64, u64)> {
    let (unit, spec) = header_val.trim().split_once('=')?;
    if !unit.trim().eq_ignore_ascii_case("bytes") {
        return None;
    }
    let first = spec.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    let start_trim = start_s.trim();
    let end_trim = end_s.trim();
    if start_trim.is_empty() {
        if total_size == 0 {
            return None;
        }
        let suffix = end_trim.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_size.saturating_sub(suffix);
        return Some((start, total_size - 1));
    }
    let start = start_trim.parse::<u64>().ok()?;
    let end_inclusive = if end_trim.is_empty() {
        None
    } else {
        Some(end_trim.parse::<u64>().ok()?)
    };
    ByteRange {
        start,
        end_inclusive,
    }
    .clamped_end(total_size)
}

async fn handle_stream_options() -> Response {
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

async fn handle_stream_head(
    Path((token, raw_media_id)): Path<(String, String)>,
    State(state): State<BridgeState>,
) -> Response {
    if token != state.session_token {
        return empty_status(StatusCode::UNAUTHORIZED);
    }
    let media_id = MediaId(raw_media_id);
    let desc = match state.session_port.lookup_descriptor(&media_id).await {
        Ok(d) => d,
        Err(_) => return empty_status(StatusCode::NOT_FOUND),
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .header(header::CONTENT_TYPE, desc.video.mime_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, desc.video.file_size_bytes.to_string())
        .body(Body::empty())
        .unwrap()
}

async fn handle_stream_get(
    Path((token, raw_media_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<BridgeState>,
) -> Response {
    if token != state.session_token {
        return empty_status(StatusCode::UNAUTHORIZED);
    }

    let media_id = MediaId(raw_media_id);
    let desc = match state.session_port.lookup_descriptor(&media_id).await {
        Ok(d) => d,
        Err(PortError::NotFound(_)) => return empty_status(StatusCode::NOT_FOUND),
        Err(_) => return empty_status(StatusCode::INTERNAL_SERVER_ERROR),
    };

    let total = desc.video.file_size_bytes;
    let is_image = desc.video.mime_type.starts_with("image/");
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    if is_image {
        state.session_port.update_playback_cursor(&media_id, 0);
        let img_bytes = match state
            .session_port
            .read_chunk(&media_id, 0, 32 * 1024 * 1024)
            .await
        {
            Ok(b) if b.is_empty() => return empty_status(StatusCode::NOT_FOUND),
            Ok(b) => b,
            Err(PortError::ComplianceBlocked(_)) => return empty_status(StatusCode::FORBIDDEN),
            Err(PortError::NotFound(_)) => return empty_status(StatusCode::NOT_FOUND),
            Err(_) => return empty_status(StatusCode::INTERNAL_SERVER_ERROR),
        };
        let actual_total = img_bytes.len() as u64;
        if let Some(raw_range) = range_hdr {
            let Some((start, requested_end)) = parse_http_range_for_total(raw_range, actual_total)
            else {
                return range_not_satisfiable(actual_total);
            };
            let capped_end = requested_end.min(start + MAX_SINGLE_RESPONSE_CHUNK - 1);
            let slice = img_bytes.slice((start as usize)..=(capped_end as usize));
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(
                    header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    "Content-Range, Accept-Ranges, Content-Length",
                )
                .header(header::CONTENT_TYPE, desc.video.mime_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{capped_end}/{actual_total}"),
                )
                .header(header::CONTENT_LENGTH, slice.len().to_string())
                .body(Body::from(slice))
                .unwrap();
        }
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "Content-Range, Accept-Ranges, Content-Length",
            )
            .header(header::CONTENT_TYPE, desc.video.mime_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, actual_total.to_string())
            .body(Body::from(img_bytes))
            .unwrap();
    }

    if let Some(raw_range) = range_hdr {
        let Some((start, requested_end)) = parse_http_range_for_total(raw_range, total) else {
            return range_not_satisfiable(total);
        };

        let capped_end = requested_end.min(start + MAX_SINGLE_RESPONSE_CHUNK - 1);
        let len = (capped_end - start + 1) as usize;

        state.session_port.update_playback_cursor(&media_id, start);
        let bytes = match state.session_port.read_chunk(&media_id, start, len).await {
            Ok(b) => b,
            Err(PortError::ComplianceBlocked(_)) => return empty_status(StatusCode::FORBIDDEN),
            Err(PortError::NotFound(_)) => return empty_status(StatusCode::NOT_FOUND),
            Err(_) => return empty_status(StatusCode::INTERNAL_SERVER_ERROR),
        };

        let actual_end = start + (bytes.len() as u64).saturating_sub(1);
        Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "Content-Range, Accept-Ranges, Content-Length",
            )
            .header(header::CONTENT_TYPE, desc.video.mime_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{actual_end}/{total}"),
            )
            .header(header::CONTENT_LENGTH, bytes.len().to_string())
            .body(Body::from(bytes))
            .unwrap()
    } else {
        // RFC 7233：未携带 Range 头时恒返回 200 OK + Content-Length，并按有界分片惰性流式传输（不返 206）
        if total == 0 {
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(
                    header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    "Content-Range, Accept-Ranges, Content-Length",
                )
                .header(header::CONTENT_TYPE, desc.video.mime_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, "0")
                .body(Body::empty())
                .unwrap();
        }

        let first_len = if total == 0 {
            MAX_SINGLE_RESPONSE_CHUNK as usize
        } else {
            total.min(MAX_SINGLE_RESPONSE_CHUNK) as usize
        };
        state.session_port.update_playback_cursor(&media_id, 0);
        let first_chunk = match state.session_port.read_chunk(&media_id, 0, first_len).await {
            Ok(b) => b,
            Err(PortError::ComplianceBlocked(_)) => return empty_status(StatusCode::FORBIDDEN),
            Err(PortError::NotFound(_)) => return empty_status(StatusCode::NOT_FOUND),
            Err(_) => return empty_status(StatusCode::INTERNAL_SERVER_ERROR),
        };
        let next_offset = first_chunk.len() as u64;
        let single_shot = total == 0 || next_offset >= total || first_chunk.len() < first_len;
        let content_len = if single_shot { next_offset } else { total };

        let body = if single_shot {
            Body::from(first_chunk)
        } else {
            struct FullStreamState {
                first_chunk: Option<bytes::Bytes>,
                offset: u64,
                total: u64,
                port: Arc<dyn StreamSessionPort>,
                media_id: MediaId,
            }
            let init_state = FullStreamState {
                first_chunk: Some(first_chunk),
                offset: next_offset,
                total,
                port: Arc::clone(&state.session_port),
                media_id: media_id.clone(),
            };
            let stream = futures_util::stream::unfold(init_state, |mut st| async move {
                if let Some(chunk) = st.first_chunk.take() {
                    return Some((Ok::<bytes::Bytes, std::io::Error>(chunk), st));
                }
                if st.offset >= st.total {
                    return None;
                }
                let len = (st.total - st.offset).min(MAX_SINGLE_RESPONSE_CHUNK) as usize;
                match st.port.read_chunk(&st.media_id, st.offset, len).await {
                    Ok(b) if b.is_empty() => None,
                    Ok(b) => {
                        st.offset = st.offset.saturating_add(b.len() as u64);
                        Some((Ok(b), st))
                    }
                    Err(e) => {
                        st.offset = st.total;
                        Some((Err(std::io::Error::other(e.to_string())), st))
                    }
                }
            });
            Body::from_stream(stream)
        };

        Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "Content-Range, Accept-Ranges, Content-Length",
            )
            .header(header::CONTENT_TYPE, desc.video.mime_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, content_len.to_string())
            .body(body)
            .unwrap()
    }
}

fn empty_status(code: StatusCode) -> Response {
    Response::builder()
        .status(code)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Body::empty())
        .unwrap()
}

fn range_not_satisfiable(total: u64) -> Response {
    Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length",
        )
        .header(header::CONTENT_RANGE, format!("bytes */{total}"))
        .body(Body::empty())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_bus::CoalescingEventHub;
    use core_memory::BoundedSlabPool;
    use core_ports::{ClientFormFactor, ComplianceMode};
    use core_telegram::{TelegramConfig, TelegramMediaAdapter};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn serves_accurate_http_206_byte_ranges_and_blocks_protected_videos() {
        let pool = BoundedSlabPool::for_form_factor(ClientFormFactor::AndroidTvRemote);
        let hub = CoalescingEventHub::new(32, Duration::from_millis(50));
        let adapter = Arc::new(TelegramMediaAdapter::new(
            TelegramConfig::default(),
            pool,
            hub,
        ));

        let bridge = LocalLoopbackBridge::spawn(adapter.clone()).await.unwrap();
        let addr = bridge.local_addr();

        // 1. 验证正常公开视频的跨分片边界 HTTP 206 Range 请求 (524280..=524295 跨越 512KB 分片边界!)
        let url = bridge.stream_url_for(&MediaId("tg:public_open_cinema_1042".into()));
        let path = url.strip_prefix(&format!("http://{addr}")).unwrap();

        let mut sock = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=524280-524295\r\nConnection: close\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        sock.read_to_end(&mut resp).await.unwrap();
        let header_end = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("valid HTTP response")
            + 4;
        let headers_str = String::from_utf8_lossy(&resp[..header_end]);
        let body = &resp[header_end..];

        assert!(headers_str.starts_with("HTTP/1.1 206 Partial Content"));
        assert!(headers_str
            .to_ascii_lowercase()
            .contains("content-range: bytes 524280-524295/8388608"));
        assert_eq!(body.len(), 16);
        for (i, &b) in body.iter().enumerate() {
            let pos = 524280u64 + (i as u64);
            let expected = ((pos.wrapping_mul(31).wrapping_add(17)) & 0xFF) as u8;
            assert_eq!(b, expected, "byte mismatch at offset {pos}");
        }

        // 2. 验证 Strict 合规模式下 noforwards 防保存保护的视频被 403 Forbidden 硬拦截，
        //    而在 Permissive (Pro) 模式下可正常 Range 206 播放
        let protected_url = bridge.stream_url_for(&MediaId("tg:protected_209918231_312".into()));
        let protected_path = protected_url
            .strip_prefix(&format!("http://{addr}"))
            .unwrap();
        let mut sock2 = TcpStream::connect(addr).await.unwrap();
        let req2 = format!(
            "GET {protected_path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=0-63\r\nConnection: close\r\n\r\n"
        );
        sock2.write_all(req2.as_bytes()).await.unwrap();
        let mut resp2 = Vec::new();
        sock2.read_to_end(&mut resp2).await.unwrap();
        let resp2_str = String::from_utf8_lossy(&resp2);
        assert!(
            resp2_str.starts_with("HTTP/1.1 403 Forbidden"),
            "Strict mode should return 403 Forbidden for noforwards media, got: {resp2_str}"
        );

        let pool_p = BoundedSlabPool::for_form_factor(ClientFormFactor::AndroidTvRemote);
        let hub_p = CoalescingEventHub::new(32, Duration::from_millis(50));
        let cfg_p = TelegramConfig {
            compliance_mode: ComplianceMode::Permissive,
            ..TelegramConfig::default()
        };
        let adapter_p = Arc::new(TelegramMediaAdapter::new(cfg_p, pool_p, hub_p));
        let bridge_p = LocalLoopbackBridge::spawn(adapter_p).await.unwrap();
        let addr_p = bridge_p.local_addr();
        let url_p = bridge_p.stream_url_for(&MediaId("tg:protected_209918231_312".into()));
        let path_p = url_p.strip_prefix(&format!("http://{addr_p}")).unwrap();
        let mut sock_p = TcpStream::connect(addr_p).await.unwrap();
        let req_p = format!(
            "GET {path_p} HTTP/1.1\r\nHost: {addr_p}\r\nRange: bytes=0-63\r\nConnection: close\r\n\r\n"
        );
        sock_p.write_all(req_p.as_bytes()).await.unwrap();
        let mut resp_p = Vec::new();
        sock_p.read_to_end(&mut resp_p).await.unwrap();
        let resp_p_str = String::from_utf8_lossy(&resp_p);
        assert!(resp_p_str.starts_with("HTTP/1.1 206 Partial Content"));

        // 3. 验证 RFC 7233 后缀区间 bytes=-16 / bytes=-0 与无 Range GET 200 OK 全量流式传输
        let mut sock_suffix = TcpStream::connect(addr).await.unwrap();
        let req_suffix = format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=-16\r\nConnection: close\r\n\r\n"
        );
        sock_suffix.write_all(req_suffix.as_bytes()).await.unwrap();
        let mut resp_suffix = Vec::new();
        sock_suffix.read_to_end(&mut resp_suffix).await.unwrap();
        let s_hdr_end = resp_suffix
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("valid suffix response")
            + 4;
        let s_hdr = String::from_utf8_lossy(&resp_suffix[..s_hdr_end]);
        let s_body = &resp_suffix[s_hdr_end..];
        assert!(s_hdr.starts_with("HTTP/1.1 206 Partial Content"));
        assert!(s_hdr
            .to_ascii_lowercase()
            .contains("content-range: bytes 8388592-8388607/8388608"));
        assert_eq!(s_body.len(), 16);
        for (i, &b) in s_body.iter().enumerate() {
            let pos = 8388592u64 + (i as u64);
            let expected = ((pos.wrapping_mul(31).wrapping_add(17)) & 0xFF) as u8;
            assert_eq!(b, expected, "suffix byte mismatch at {pos}");
        }

        let mut sock_zero = TcpStream::connect(addr).await.unwrap();
        let req_zero = format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: bytes=-0\r\nConnection: close\r\n\r\n"
        );
        sock_zero.write_all(req_zero.as_bytes()).await.unwrap();
        let mut resp_zero = Vec::new();
        sock_zero.read_to_end(&mut resp_zero).await.unwrap();
        let resp_zero_str = String::from_utf8_lossy(&resp_zero);
        assert!(resp_zero_str.starts_with("HTTP/1.1 416"));
        assert!(resp_zero_str
            .to_ascii_lowercase()
            .contains("access-control-allow-origin: *"));

        let mut sock_full = TcpStream::connect(addr).await.unwrap();
        let req_full = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        sock_full.write_all(req_full.as_bytes()).await.unwrap();
        let mut resp_full = Vec::new();
        sock_full.read_to_end(&mut resp_full).await.unwrap();
        let f_hdr_end = resp_full
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("valid 200 full response")
            + 4;
        let f_hdr = String::from_utf8_lossy(&resp_full[..f_hdr_end]);
        assert!(f_hdr.starts_with("HTTP/1.1 200 OK"));
        assert!(f_hdr
            .to_ascii_lowercase()
            .contains("content-length: 8388608"));
        assert_eq!(resp_full[f_hdr_end..].len(), 8388608);
    }
}
