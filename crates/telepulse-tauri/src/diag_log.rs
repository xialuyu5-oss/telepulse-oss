//! `diag_log`: 解析与下载诊断日志持久化（`.telepulse_data/logs/resolver.jsonl` 与可读版 `resolver.log`）。
//!
//! 特点：
//! 1. 进程内互斥串行写入与单文件 2 MB 自动轮转（保留 `.prev` 上一代备份）；
//! 2. 自动脱敏代理账号密码 (`://user:pass@`)、`api_hash`、`Cookie:` 等敏感凭据并安全截断长文本；
//! 3. 向前端诊断弹窗提供按时间倒序读取、清空与 Explorer 定位日志文件接口。

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FIELD_CHARS: usize = 4096;
const DIAG_QUEUE_CAP: usize = 512;

enum DiagLogJob {
    Append {
        data_dir: PathBuf,
        entry: Box<DiagLogEntry>,
    },
    Flush(mpsc::Sender<()>),
}

static LOG_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static NEXT_LOG_ID: AtomicU64 = AtomicU64::new(1);
static DIAG_LOG_TX: OnceLock<SyncSender<DiagLogJob>> = OnceLock::new();

fn diag_log_sender() -> &'static SyncSender<DiagLogJob> {
    DIAG_LOG_TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<DiagLogJob>(DIAG_QUEUE_CAP);
        let _ = std::thread::Builder::new()
            .name("telepulse-diag-log".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        DiagLogJob::Append { data_dir, entry } => {
                            write_diag_entry_sync(&data_dir, &entry);
                        }
                        DiagLogJob::Flush(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            });
        tx
    })
}

pub fn flush_diag_log_queue() {
    let Some(tx) = DIAG_LOG_TX.get() else {
        return;
    };
    let (ack_tx, ack_rx) = mpsc::channel();
    if tx.send(DiagLogJob::Flush(ack_tx)).is_ok() {
        let _ = ack_rx.recv_timeout(Duration::from_secs(2));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagLogEntry {
    pub id: u64,
    pub timestamp_ms: u64,
    pub action: String,
    pub engine: String,
    pub platform: String,
    pub url: String,
    pub ok: bool,
    pub elapsed_ms: u64,
    pub proxy_used: String,
    pub summary: String,
    pub detail: String,
}

fn lock_log() -> std::sync::MutexGuard<'static, ()> {
    LOG_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn next_entry_id() -> u64 {
    NEXT_LOG_ID.fetch_add(1, Ordering::Relaxed)
}

fn is_sensitive_query_param(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "sig"
            | "signature"
            | "token"
            | "access_token"
            | "auth"
            | "key"
            | "api_key"
            | "apikey"
            | "secret"
            | "session"
            | "sess"
            | "cookie"
            | "hdnts"
            | "policy"
            | "wssecret"
            | "sign"
            | "pass"
            | "password"
            | "credential"
            | "x-amz-signature"
            | "x-amz-credential"
            | "x-amz-security-token"
            | "x-goog-signature"
            | "x-goog-credential"
            | "x-oss-signature"
            | "x-cos-signature"
    ) || name_lower.ends_with("_token")
        || name_lower.ends_with("_sig")
        || name_lower.ends_with("_signature")
        || name_lower.ends_with("_secret")
        || name_lower.ends_with("_key")
}

fn redact_url_query_string(url_token: &str) -> String {
    let (before_frag, frag) = match url_token.find('#') {
        Some(idx) => (&url_token[..idx], Some(&url_token[idx..])),
        None => (url_token, None),
    };
    let Some(q_idx) = before_frag.find('?') else {
        return url_token.to_string();
    };
    let base = &before_frag[..q_idx + 1];
    let query = &before_frag[q_idx + 1..];
    let mut out = String::with_capacity(url_token.len());
    out.push_str(base);
    for (idx, part) in query.split('&').enumerate() {
        if idx > 0 {
            out.push('&');
        }
        if let Some((k, _v)) = part.split_once('=') {
            let k_lower = k.trim().to_ascii_lowercase();
            if is_sensitive_query_param(&k_lower) {
                out.push_str(k);
                out.push_str("=***");
            } else {
                out.push_str(part);
            }
        } else {
            out.push_str(part);
        }
    }
    if let Some(f) = frag {
        out.push_str(f);
    }
    out
}

fn mask_url_queries(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rem = input;
    while let Some(scheme_pos) = rem.find("://") {
        let head_end = scheme_pos + 3;
        out.push_str(&rem[..head_end]);
        rem = &rem[head_end..];
        let token_end = rem
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | ','))
            .unwrap_or(rem.len());
        let url_tail = &rem[..token_end];
        out.push_str(&redact_url_query_string(url_tail));
        rem = &rem[token_end..];
    }
    out.push_str(rem);
    out
}

/// 脱敏代理口令、预签名 query 参数、`Cookie:`、`api_hash` 与超长文本，防止日志体积失控或泄露凭据
pub fn redact_sensitive(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_FIELD_CHARS + 32));
    let mut rest = raw;

    // 1. 脱敏 URL 中的 user:pass@
    while let Some(scheme_pos) = rest.find("://") {
        let head_end = scheme_pos + 3;
        out.push_str(&rest[..head_end]);
        rest = &rest[head_end..];
        let auth_bound = rest
            .find(['/', '?', '#', '\r', '\n', ' ', '\t'])
            .unwrap_or(rest.len());
        let authority = &rest[..auth_bound];
        if let Some(at_pos) = authority.find('@') {
            out.push_str("***@");
            out.push_str(&authority[at_pos + 1..]);
            rest = &rest[auth_bound..];
        }
    }
    out.push_str(rest);

    // 2. 脱敏 URL 查询串中的签名/令牌/密钥参数
    let query_masked = mask_url_queries(&out);

    // 3. 逐行掩码敏感头/键值参数
    let masked_lines: Vec<String> = query_masked
        .lines()
        .map(mask_line_secrets)
        .collect();
    let mut joined = masked_lines.join("\n");
    if raw.ends_with('\n') && !joined.ends_with('\n') {
        joined.push('\n');
    }

    truncate_utf8(&joined, MAX_FIELD_CHARS)
}

fn mask_key_value_ci(line: &str, key_lower: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rem = line;
    while !rem.is_empty() {
        let lower = rem.to_ascii_lowercase();
        let Some(pos) = lower.find(key_lower) else {
            out.push_str(rem);
            break;
        };
        if pos > 0 {
            let prev = rem[..pos].chars().next_back().unwrap_or(' ');
            if prev.is_ascii_alphanumeric() || prev == '_' {
                let step = pos + key_lower.len();
                out.push_str(&rem[..step]);
                rem = &rem[step..];
                continue;
            }
        }
        let after_key = &rem[pos + key_lower.len()..];
        let ws_after_key = after_key
            .find(|c: char| c != ' ' && c != '\t')
            .unwrap_or(after_key.len());
        let sep_slice = &after_key[ws_after_key..];
        let Some(sep_ch) = sep_slice.chars().next().filter(|&c| c == '=' || c == ':') else {
            let step = pos + key_lower.len();
            out.push_str(&rem[..step]);
            rem = &rem[step..];
            continue;
        };
        let sep_len = sep_ch.len_utf8();
        let after_sep = &sep_slice[sep_len..];
        let ws_after_sep = after_sep
            .find(|c: char| c != ' ' && c != '\t')
            .unwrap_or(after_sep.len());
        let val_raw = &after_sep[ws_after_sep..];

        let prefix_len = pos + key_lower.len() + ws_after_key + sep_len + ws_after_sep;
        out.push_str(&rem[..prefix_len]);

        if let Some(q) = val_raw.chars().next().filter(|&c| c == '"' || c == '\'') {
            out.push(q);
            let inner = &val_raw[q.len_utf8()..];
            let close = inner.find(q).unwrap_or(inner.len());
            out.push_str("***");
            if close < inner.len() {
                out.push(q);
                rem = &inner[close + q.len_utf8()..];
            } else {
                rem = "";
            }
        } else {
            let val_end = val_raw
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ',' | ';'))
                .unwrap_or(val_raw.len());
            out.push_str("***");
            rem = &val_raw[val_end..];
        }
    }
    out
}

fn mask_line_secrets(line: &str) -> String {
    let mut cur = line.to_string();
    for key in [
        "api_hash",
        "password",
        "api_key",
        "access_token",
        "session_token",
        "device_secret",
    ] {
        cur = mask_key_value_ci(&cur, key);
    }

    let lower = cur.to_ascii_lowercase();
    for hdr in [
        "cookie:",
        "authorization:",
        "x-session-token:",
        "x-admin-token:",
    ] {
        if let Some(pos) = lower.find(hdr) {
            let cut = pos + hdr.len();
            return format!("{} ***", &cur[..cut]);
        }
    }
    cur
}

fn truncate_utf8(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let truncated: String = s.chars().take(max_chars).collect();
    format!("{truncated}…[truncated]")
}

fn rotate_if_oversized(path: &Path, prev_path: &Path, incoming_bytes: u64) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len().saturating_add(incoming_bytes) <= MAX_LOG_BYTES {
        return;
    }
    let bak_path = prev_path.with_extension("bak");
    let had_prev = prev_path.exists();
    if had_prev {
        let _ = fs::remove_file(&bak_path);
        if fs::rename(prev_path, &bak_path).is_err() {
            return;
        }
    }
    match fs::rename(path, prev_path) {
        Ok(()) => {
            let _ = fs::remove_file(&bak_path);
        }
        Err(_) => {
            if had_prev && bak_path.exists() {
                let _ = fs::rename(&bak_path, prev_path);
            }
        }
    }
}

fn format_readable_block(entry: &DiagLogEntry) -> String {
    let status = if entry.ok { "OK" } else { "FAIL" };
    let mut block = format!(
        "[{}] [{}] [{}/{}] [{}] ({}ms) proxy={}\n  URL: {}\n  Summary: {}\n",
        entry.timestamp_ms,
        status,
        entry.action,
        entry.engine,
        entry.platform,
        entry.elapsed_ms,
        entry.proxy_used,
        entry.url,
        entry.summary,
    );
    if !entry.detail.trim().is_empty() {
        block.push_str("  Detail:\n");
        for line in entry.detail.lines() {
            block.push_str("    ");
            block.push_str(line);
            block.push('\n');
        }
    }
    block.push_str("---\n");
    block
}

fn write_diag_entry_sync(data_dir: &Path, entry: &DiagLogEntry) {
    let _guard = lock_log();
    let logs_dir = data_dir.join("logs");
    if fs::create_dir_all(&logs_dir).is_err() {
        return;
    }

    let jsonl_path = logs_dir.join("resolver.jsonl");
    let jsonl_prev = logs_dir.join("resolver.prev.jsonl");
    if let Ok(line) = serde_json::to_string(entry) {
        rotate_if_oversized(&jsonl_path, &jsonl_prev, (line.len() + 1) as u64);
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&jsonl_path) {
            let _ = writeln!(f, "{line}");
        }
    }

    let text_path = logs_dir.join("resolver.log");
    let text_prev = logs_dir.join("resolver.prev.log");
    let block = format_readable_block(entry);
    rotate_if_oversized(&text_path, &text_prev, block.len() as u64);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&text_path) {
        let _ = f.write_all(block.as_bytes());
    }
}

/// 异步入队写入一条持久化诊断记录（同时更新 `resolver.jsonl` 与可读 `resolver.log`）
pub fn append_diag_log(data_dir: &Path, mut entry: DiagLogEntry) {
    if entry.id == 0 {
        entry.id = next_entry_id();
    }
    if entry.timestamp_ms == 0 {
        entry.timestamp_ms = now_millis();
    }
    entry.url = redact_sensitive(&entry.url);
    entry.proxy_used = redact_sensitive(&entry.proxy_used);
    entry.summary = redact_sensitive(&entry.summary);
    entry.detail = redact_sensitive(&entry.detail);

    let sender = diag_log_sender();
    if let Err(TrySendError::Disconnected(DiagLogJob::Append { data_dir, entry })) =
        sender.try_send(DiagLogJob::Append {
            data_dir: data_dir.to_path_buf(),
            entry: Box::new(entry),
        })
    {
        write_diag_entry_sync(&data_dir, &entry);
    }
}

/// 按时间倒序读取最近 `limit` 条诊断记录（允许尾部损坏与不完整 UTF-8）
pub fn read_diag_logs(data_dir: &Path, limit: usize) -> Vec<DiagLogEntry> {
    flush_diag_log_queue();
    let cap = limit.clamp(1, 300);
    let _guard = lock_log();
    let logs_dir = data_dir.join("logs");
    let mut all = Vec::new();

    for name in ["resolver.prev.jsonl", "resolver.jsonl"] {
        let p = logs_dir.join(name);
        if let Ok(bytes) = fs::read(&p) {
            let content = String::from_utf8_lossy(&bytes);
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(entry) = serde_json::from_str::<DiagLogEntry>(trimmed) {
                    all.push(entry);
                }
            }
        }
    }

    all.reverse();
    all.truncate(cap);
    all
}

/// 清空本地诊断日志文件
pub fn clear_diag_logs(data_dir: &Path) -> Result<(), String> {
    flush_diag_log_queue();
    let _guard = lock_log();
    let logs_dir = data_dir.join("logs");
    for name in [
        "resolver.jsonl",
        "resolver.prev.jsonl",
        "resolver.log",
        "resolver.prev.log",
    ] {
        let p = logs_dir.join(name);
        if p.exists() {
            fs::remove_file(&p).map_err(|e| format!("清理日志文件 {} 失败: {e}", name))?;
        }
    }
    Ok(())
}

/// 确保诊断日志目录与 `resolver.log` 存在并返回其路径（供系统资源管理器高亮定位）
pub fn ensure_log_dir_and_file(data_dir: &Path) -> Result<PathBuf, String> {
    flush_diag_log_queue();
    let _guard = lock_log();
    let logs_dir = data_dir.join("logs");
    fs::create_dir_all(&logs_dir).map_err(|e| format!("无法创建日志目录: {e}"))?;
    let text_path = logs_dir.join("resolver.log");
    if !text_path.exists() {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&text_path)
            .map_err(|e| format!("无法创建日志文件: {e}"))?;
    }
    Ok(text_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diag_logger_redacts_rotates_and_reads_newest_first() {
        let tmp = std::env::temp_dir().join(format!("tp_diag_log_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let secret = "socks5://alice:s3cr3t@127.0.0.1:7890 api_hash=abcdef123456 Cookie: sess=xyz";
        let redacted = redact_sensitive(secret);
        assert!(!redacted.contains("alice:s3cr3t"));
        assert!(!redacted.contains("abcdef123456"));
        assert!(!redacted.contains("sess=xyz"));
        assert!(redacted.contains("socks5://***@127.0.0.1:7890"));

        append_diag_log(
            &tmp,
            DiagLogEntry {
                id: 0,
                timestamp_ms: 1000,
                action: "resolve".into(),
                engine: "yt-dlp".into(),
                platform: "YouTube".into(),
                url: "https://www.youtube.com/watch?v=test1".into(),
                ok: false,
                elapsed_ms: 420,
                proxy_used: "socks5://user:pass@127.0.0.1:7890".into(),
                summary: "403".into(),
                detail: "HTTP Error 403".into(),
            },
        );
        append_diag_log(
            &tmp,
            DiagLogEntry {
                id: 0,
                timestamp_ms: 2000,
                action: "download".into(),
                engine: "yt-dlp".into(),
                platform: "哔哩哔哩".into(),
                url: "https://www.bilibili.com/video/BV11pCEzHEA2".into(),
                ok: true,
                elapsed_ms: 1200,
                proxy_used: "direct".into(),
                summary: "done".into(),
                detail: String::new(),
            },
        );

        let logs = read_diag_logs(&tmp, 10);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].platform, "哔哩哔哩");
        assert!(logs[0].ok);
        assert_eq!(logs[1].platform, "YouTube");
        assert!(!logs[1].ok);
        assert_eq!(logs[1].proxy_used, "socks5://***@127.0.0.1:7890");

        let log_file = ensure_log_dir_and_file(&tmp).unwrap();
        assert!(log_file.is_file());

        clear_diag_logs(&tmp).unwrap();
        assert!(read_diag_logs(&tmp, 10).is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn redacts_presigned_query_tokens_quoted_keys_and_handles_corrupt_utf8_tail() {
        let tmp = std::env::temp_dir().join(format!("tp_diag_log_adv_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let sample = "https://cdn.example.com/v.mp4?v=ok1&X-Amz-Signature=deadbeef&X-Amz-Security-Token=tok123&sig=abc&hdnts=exp=99~hmac=xyz api_hash = \"11223344\" password: 'pw' Authorization: Bearer secretTok";
        let masked = redact_sensitive(sample);
        assert!(masked.contains("v=ok1"), "non-secret param must remain");
        assert!(!masked.contains("deadbeef"));
        assert!(!masked.contains("tok123"));
        assert!(!masked.contains("hmac=xyz"));
        assert!(!masked.contains("11223344"));
        assert!(!masked.contains("'pw'"));
        assert!(!masked.contains("secretTok"));

        let logs_dir = tmp.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        let valid_line = serde_json::to_string(&DiagLogEntry {
            id: 99,
            timestamp_ms: 1234,
            action: "resolve".into(),
            engine: "yt-dlp".into(),
            platform: "YouTube".into(),
            url: "https://example.com/?token=secret999&id=7".into(),
            ok: true,
            elapsed_ms: 10,
            proxy_used: "direct".into(),
            summary: "ok".into(),
            detail: String::new(),
        })
        .unwrap();
        let mut raw_bytes = valid_line.into_bytes();
        raw_bytes.extend_from_slice(b"\n{\"truncated\":");
        raw_bytes.extend_from_slice(&[0xE4, 0xB8]); // broken UTF-8 tail
        fs::write(logs_dir.join("resolver.jsonl"), raw_bytes).unwrap();

        let rows = read_diag_logs(&tmp, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, 99);

        let _ = fs::remove_dir_all(&tmp);
    }
}
