//! `system_ops`: 原生桌面系统辅助能力（代理端口探测与测速、播放器扫描与拉起、
//! 资源管理器定位、磁盘空间读取、`mtproto_session.json` DC 读取、`.resume.json` 位图读取）。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedProxy {
    pub host: String,
    pub port: u16,
    pub protocol: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyTestResult {
    pub ok: bool,
    pub dc: u8,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedPlayer {
    pub id: String,
    pub name: String,
    pub path: Option<String>,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeBitmapInfo {
    pub total_chunks: usize,
    pub done_chunks: usize,
    pub completed_bytes: u64,
    pub total_bytes: u64,
    pub cells: Vec<u8>,
}

#[derive(Debug, Clone, Deserialize)]
struct DiskResumeManifest {
    total_bytes: u64,
    chunk_size: usize,
    done: Vec<bool>,
}

/// 并发扫描本机常见代理端口（350ms 超时），返回活跃代理端口列表
pub async fn detect_local_proxies() -> Vec<DetectedProxy> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return Vec::new();
    }
    let candidates: &[(u16, &str, &str)] = &[
        (7897, "socks5", "Clash Verge"),
        (7890, "socks5", "Clash"),
        (10808, "socks5", "v2rayN"),
        (10809, "http", "v2rayN HTTP"),
        (7891, "socks5", "Clash SOCKS"),
        (20170, "socks5", "v2rayA"),
        (20171, "http", "v2rayA HTTP"),
    ];

    let mut handles = Vec::with_capacity(candidates.len());
    for &(port, protocol, label) in candidates {
        handles.push(tokio::spawn(async move {
            let addr = format!("127.0.0.1:{port}");
            match tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(&addr)).await
            {
                Ok(Ok(_stream)) => Some(DetectedProxy {
                    host: "127.0.0.1".into(),
                    port,
                    protocol: protocol.into(),
                    label: label.into(),
                }),
                _ => None,
            }
        }));
    }

    let mut found = Vec::new();
    for h in handles {
        if let Ok(Some(item)) = h.await {
            found.push(item);
        }
    }
    found
}

/// 测试通过指定代理（或直连）访问 Telegram DC5 (`149.154.171.5:443`) 的真实延迟
pub async fn test_proxy_connection(proxy_url: Option<String>) -> ProxyTestResult {
    let target_ip: [u8; 4] = [149, 154, 171, 5];
    let target_port: u16 = 443;
    let target_str = "149.154.171.5:443";

    let cleaned = proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let started = Instant::now();
    let res: Result<(), String> = tokio::time::timeout(Duration::from_secs(5), async move {
        match cleaned {
            None => {
                TcpStream::connect(target_str)
                    .await
                    .map_err(|e| format!("直连 Telegram 超时或被重置: {e}"))?;
                Ok(())
            }
            Some(url) if url.starts_with("http://") || url.starts_with("https://") => {
                let host_port = url
                    .strip_prefix("http://")
                    .or_else(|| url.strip_prefix("https://"))
                    .unwrap_or(&url)
                    .trim_end_matches('/');
                let mut stream = TcpStream::connect(host_port)
                    .await
                    .map_err(|e| format!("无法连接代理 {host_port}: {e}"))?;
                let req = format!(
                    "CONNECT {target_str} HTTP/1.1\r\nHost: {target_str}\r\n\r\n"
                );
                stream
                    .write_all(req.as_bytes())
                    .await
                    .map_err(|e| format!("代理握手发送失败: {e}"))?;
                let mut buf = [0u8; 256];
                let n = stream
                    .read(&mut buf)
                    .await
                    .map_err(|e| format!("代理握手响应读取失败: {e}"))?;
                let head = String::from_utf8_lossy(&buf[..n]);
                if !head.contains(" 200 ") {
                    return Err(format!("HTTP 代理拒绝隧道请求: {}", head.lines().next().unwrap_or("")));
                }
                Ok(())
            }
            Some(url) => {
                let host_port = url
                    .strip_prefix("socks5://")
                    .or_else(|| url.strip_prefix("socks://"))
                    .unwrap_or(&url)
                    .trim_end_matches('/');
                let mut stream = TcpStream::connect(host_port)
                    .await
                    .map_err(|e| format!("无法连接 SOCKS5 代理 {host_port}（端口可能未监听）: {e}"))?;
                // SOCKS5 问候：VER=5, NMETHODS=1, NOAUTH=0
                stream
                    .write_all(&[0x05, 0x01, 0x00])
                    .await
                    .map_err(|e| format!("SOCKS5 握手发送失败: {e}"))?;
                let mut greet = [0u8; 2];
                stream
                    .read_exact(&mut greet)
                    .await
                    .map_err(|e| format!("SOCKS5 代理无响应: {e}"))?;
                if greet[0] != 0x05 || greet[1] != 0x00 {
                    return Err("SOCKS5 代理拒绝免密认证握手".into());
                }
                // SOCKS5 CONNECT IPv4 149.154.171.5:443
                let mut req = Vec::with_capacity(10);
                req.extend_from_slice(&[0x05, 0x01, 0x00, 0x01]);
                req.extend_from_slice(&target_ip);
                req.extend_from_slice(&target_port.to_be_bytes());
                stream
                    .write_all(&req)
                    .await
                    .map_err(|e| format!("SOCKS5 CONNECT 发送失败: {e}"))?;
                let mut reply = [0u8; 10];
                stream
                    .read_exact(&mut reply)
                    .await
                    .map_err(|e| format!("代理连接 Telegram 超时或中断: {e}"))?;
                if reply[1] != 0x00 {
                    return Err(format!("SOCKS5 连接 Telegram 失败（错误码 0x{:02x}）", reply[1]));
                }
                Ok(())
            }
        }
    })
    .await
    .map_err(|_| "连接 Telegram 超时（5s 无响应）".to_string())
    .and_then(|inner| inner);

    match res {
        Ok(()) => ProxyTestResult {
            ok: true,
            dc: 5,
            latency_ms: Some(started.elapsed().as_millis().max(1) as u64),
            error: None,
        },
        Err(err) => ProxyTestResult {
            ok: false,
            dc: 5,
            latency_ms: None,
            error: Some(err),
        },
    }
}

fn find_in_path(exe_name: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().to_string());
        }
    }
    None
}

fn first_existing(paths: Vec<PathBuf>) -> Option<String> {
    paths
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
}

/// 扫描本机已安装的桌面播放器，并始终提供“系统默认播放器”作为兜底项
pub fn detect_players() -> Vec<DetectedPlayer> {
    let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let prog = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let prog86 =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());

    let potplayer = find_in_path("PotPlayerMini64.exe")
        .or_else(|| find_in_path("PotPlayerMini.exe"))
        .or_else(|| {
            first_existing(vec![
                PathBuf::from(&prog).join(r"DAUM\PotPlayer\PotPlayerMini64.exe"),
                PathBuf::from(&prog86).join(r"DAUM\PotPlayer\PotPlayerMini.exe"),
                PathBuf::from(&local_app).join(r"DAUM\PotPlayer\PotPlayerMini64.exe"),
                PathBuf::from(r"D:\Program Files\DAUM\PotPlayer\PotPlayerMini64.exe"),
                PathBuf::from(r"D:\Tools\PotPlayer\PotPlayerMini64.exe"),
            ])
        });

    let vlc = find_in_path("vlc.exe").or_else(|| {
        first_existing(vec![
            PathBuf::from(&prog).join(r"VideoLAN\VLC\vlc.exe"),
            PathBuf::from(&prog86).join(r"VideoLAN\VLC\vlc.exe"),
            PathBuf::from(r"D:\Tools\VLC\vlc.exe"),
        ])
    });

    let mpv = find_in_path("mpv.exe").or_else(|| {
        first_existing(vec![
            PathBuf::from(&prog).join(r"mpv\mpv.exe"),
            PathBuf::from(&local_app).join(r"Programs\mpv\mpv.exe"),
            PathBuf::from(r"D:\Tools\mpv\mpv.exe"),
            PathBuf::from(r"C:\Tools\mpv\mpv.exe"),
        ])
    });

    vec![
        DetectedPlayer {
            id: "potplayer".into(),
            name: "PotPlayer".into(),
            installed: potplayer.is_some(),
            path: potplayer,
        },
        DetectedPlayer {
            id: "vlc".into(),
            name: "VLC".into(),
            installed: vlc.is_some(),
            path: vlc,
        },
        DetectedPlayer {
            id: "mpv".into(),
            name: "MPV".into(),
            installed: mpv.is_some(),
            path: mpv,
        },
        DetectedPlayer {
            id: "system".into(),
            name: "系统默认播放器".into(),
            installed: true,
            path: None,
        },
    ]
}

/// 启动桌面播放器或系统默认关联程序播放本地文件或本机 HTTP 206 流地址
pub fn launch_player(
    player_id: &str,
    custom_path: Option<&str>,
    target: &str,
) -> Result<(), String> {
    let custom_valid = custom_path
        .map(str::trim)
        .filter(|p| !p.is_empty() && Path::new(p).is_file())
        .map(|s| s.to_string());

    let resolved = custom_valid.or_else(|| {
        detect_players()
            .into_iter()
            .find(|p| p.id == player_id && p.installed)
            .and_then(|p| p.path)
    });

    let effective_target = {
        let t = target.trim();
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("tg://") {
            t.to_string()
        } else {
            #[cfg(target_os = "windows")]
            {
                strip_win32_verbatim_prefix(t)
            }
            #[cfg(not(target_os = "windows"))]
            {
                t.to_string()
            }
        }
    };

    if let Some(exe) = resolved {
        std::process::Command::new(exe)
            .arg(&effective_target)
            .spawn()
            .map_err(|e| format!("启动播放器失败: {e}"))?;
        return Ok(());
    }

    open_with_os_default(&effective_target)
}

#[cfg(target_os = "windows")]
fn encode_utf16_z(s: &str) -> Result<Vec<u16>, String> {
    if s.contains('\0') || s.contains('\r') || s.contains('\n') {
        return Err("目标路径或链接包含非法控制字符".into());
    }
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
}

pub fn open_with_os_default(target: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let raw_t = target.trim();
        let lower = raw_t.to_ascii_lowercase();
        let trimmed = if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("tg://")
        {
            raw_t.to_string()
        } else {
            strip_win32_verbatim_prefix(raw_t)
        };
        if trimmed.is_empty() {
            return Err("打开目标为空".into());
        }
        let op_w: Vec<u16> = "open\0".encode_utf16().collect();
        let target_w = encode_utf16_z(&trimmed)?;
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }
        const SW_SHOWNORMAL: i32 = 1;
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op_w.as_ptr(),
                target_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if rc <= 32 {
            return Err(format!("调用系统默认打开失败 (ShellExecuteW rc={rc})"));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("调用 macOS 打开失败: {e}"))?;
        return Ok(());
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = target;
        Err("移动端请直接使用程序内播放器或系统分享打开".into())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android", target_os = "ios")))]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("调用系统打开失败: {e}"))?;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn strip_win32_verbatim_prefix(raw: &str) -> String {
    let slashed = raw.trim().replace('/', "\\");
    if let Some(unc) = slashed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = slashed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        slashed
    }
}

#[cfg(target_os = "windows")]
pub fn normalize_windows_path(raw: &str) -> PathBuf {
    let cleaned = strip_win32_verbatim_prefix(raw);
    let candidate = PathBuf::from(&cleaned);
    let abs = if candidate.is_relative() {
        std::env::current_dir()
            .map(|cwd| cwd.join(&candidate))
            .unwrap_or(candidate)
    } else {
        candidate
    };
    if let Ok(canon) = std::fs::canonicalize(&abs) {
        return PathBuf::from(strip_win32_verbatim_prefix(&canon.to_string_lossy()));
    }
    PathBuf::from(strip_win32_verbatim_prefix(&abs.to_string_lossy()))
}

#[cfg(target_os = "windows")]
pub fn build_explorer_select_raw_arg(path: &Path) -> String {
    let normalized = strip_win32_verbatim_prefix(&path.to_string_lossy());
    format!("/select,\"{normalized}\"")
}

#[cfg(target_os = "windows")]
fn reveal_file_win32(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> i32;
        fn CoUninitialize();
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ILCreateFromPathW(psz_path: *const u16) -> *mut c_void;
        fn SHOpenFolderAndSelectItems(
            pidl_folder: *const c_void,
            cidl: u32,
            apidl: *const *const c_void,
            dw_flags: u32,
        ) -> i32;
        fn ILFree(pidl: *mut c_void);
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let co_hr = CoInitializeEx(
            std::ptr::null_mut(),
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        );
        let pidl = ILCreateFromPathW(wide.as_ptr());
        let res = if pidl.is_null() {
            Err("ILCreateFromPathW 返回空 PIDL".to_string())
        } else {
            let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
            ILFree(pidl);
            if hr >= 0 {
                Ok(())
            } else {
                Err(format!("SHOpenFolderAndSelectItems 失败 (hr=0x{hr:08x})"))
            }
        };
        if co_hr >= 0 {
            CoUninitialize();
        }
        res
    }
}

pub fn reveal_in_explorer(path_str: &str) -> Result<(), String> {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return Err("路径为空".into());
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = trimmed;
        return Err("移动端文件已保存在应用媒体目录，请在传输列表直接播放或剪辑".into());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let target = normalize_windows_path(trimmed);
        if target.is_file() {
            if reveal_file_win32(&target).is_ok() {
                return Ok(());
            }
            std::process::Command::new("explorer.exe")
                .raw_arg(build_explorer_select_raw_arg(&target))
                .spawn()
                .map_err(|e| format!("无法打开资源管理器: {e}"))?;
            return Ok(());
        }

        let mut dir_cand = if target.is_dir() {
            target
        } else {
            target
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(r"C:\"))
        };
        while !dir_cand.is_dir() {
            let Some(p) = dir_cand.parent() else {
                break;
            };
            dir_cand = p.to_path_buf();
        }
        if !dir_cand.is_dir() {
            dir_cand = std::env::current_dir().unwrap_or_else(|_| PathBuf::from(r"C:\"));
        }
        let final_dir = normalize_windows_path(&dir_cand.to_string_lossy());
        std::process::Command::new("explorer.exe")
            .arg(&final_dir)
            .spawn()
            .map_err(|e| format!("无法打开文件夹: {e}"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "android", target_os = "ios")))]
    {
        let p = Path::new(trimmed);
        let dir = if p.is_dir() {
            p
        } else {
            p.parent().unwrap_or_else(|| Path::new("."))
        };
        open_with_os_default(&dir.to_string_lossy())
    }
}

#[cfg(target_os = "windows")]
fn recycle_file_win32(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    const FO_DELETE: u32 = 0x0003;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;

    #[repr(C)]
    struct ShFileOpStructW {
        hwnd: *mut c_void,
        w_func: u32,
        p_from: *const u16,
        p_to: *const u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut c_void,
        lpsz_progress_title: *const u16,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(lp_file_op: *mut ShFileOpStructW) -> i32;
    }

    let cleaned = strip_win32_verbatim_prefix(&path.to_string_lossy());
    if cleaned.contains('\0') {
        return Err("路径包含非法空字符".into());
    }
    let wide: Vec<u16> = Path::new(&cleaned)
        .as_os_str()
        .encode_wide()
        .chain([0u16, 0u16])
        .collect();

    let mut op = ShFileOpStructW {
        hwnd: std::ptr::null_mut(),
        w_func: FO_DELETE,
        p_from: wide.as_ptr(),
        p_to: std::ptr::null(),
        f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT,
        f_any_operations_aborted: 0,
        h_name_mappings: std::ptr::null_mut(),
        lpsz_progress_title: std::ptr::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 || op.f_any_operations_aborted != 0 {
        return Err(format!("移入回收站失败 (SHFileOperationW rc={rc})"));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalFileMeta {
    pub exists: bool,
    pub size_bytes: u64,
    pub modified_ms: u64,
    #[serde(default)]
    pub missing_confirmed: bool,
}

/// 批量检查本地文件是否存在及其大小/修改时间，供前端媒体列表同步与按大小/日期排序使用
pub fn check_local_files_meta(paths: &[String]) -> Vec<LocalFileMeta> {
    paths
        .iter()
        .map(|raw| {
            #[cfg(target_os = "windows")]
            let raw = raw.trim();
            if raw.is_empty() {
                return LocalFileMeta {
                    exists: false,
                    size_bytes: 0,
                    modified_ms: 0,
                    missing_confirmed: true,
                };
            }
            #[cfg(target_os = "windows")]
            let path = normalize_windows_path(raw);
            #[cfg(not(target_os = "windows"))]
            let path = PathBuf::from(raw);

            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let modified_ms = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    LocalFileMeta {
                        exists: true,
                        size_bytes: meta.len(),
                        modified_ms,
                        missing_confirmed: false,
                    }
                }
                Ok(_) => LocalFileMeta {
                    exists: false,
                    size_bytes: 0,
                    modified_ms: 0,
                    missing_confirmed: true,
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => LocalFileMeta {
                    exists: false,
                    size_bytes: 0,
                    modified_ms: 0,
                    missing_confirmed: true,
                },
                Err(_) => LocalFileMeta {
                    exists: false,
                    size_bytes: 0,
                    modified_ms: 0,
                    missing_confirmed: false,
                },
            }
        })
        .collect()
}

/// 将指定本地原片安全移入系统回收站；严格校验文件存在且绝不与导出成片路径冲突
pub fn trash_local_file(path_str: &str, guard_output_path: Option<&str>) -> Result<(), String> {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return Err("原片路径为空".into());
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = guard_output_path;
        let target = PathBuf::from(trimmed);
        if !target.is_file() {
            return Err("原片文件不存在或已被移除".into());
        }
        return std::fs::remove_file(&target).map_err(|e| format!("删除原片失败: {e}"));
    }
    #[cfg(target_os = "windows")]
    {
        let target = normalize_windows_path(trimmed);
        if !target.is_file() {
            return Err("原片文件不存在或已被移除".into());
        }
        if let Some(out_raw) = guard_output_path.map(str::trim).filter(|s| !s.is_empty()) {
            let out_norm = normalize_windows_path(out_raw);
            if target
                .to_string_lossy()
                .eq_ignore_ascii_case(&out_norm.to_string_lossy())
            {
                return Err("原片路径与导出成片路径相同，已阻止删除".into());
            }
        }
        let mut last_err = String::new();
        for attempt in 0..3 {
            match recycle_file_win32(&target) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = e;
                    if attempt < 2 {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                }
            }
        }
        Err(last_err)
    }
    #[cfg(target_os = "macos")]
    {
        let target = PathBuf::from(trimmed);
        if !target.is_file() {
            return Err("原片文件不存在或已被移除".into());
        }
        if let Some(out_raw) = guard_output_path.map(str::trim).filter(|s| !s.is_empty()) {
            if target == Path::new(out_raw) {
                return Err("原片路径与导出成片路径相同，已阻止删除".into());
            }
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "未检测到用户主目录，无法移入废纸篓".to_string())?;
        let trash_dir = home.join(".Trash");
        std::fs::create_dir_all(&trash_dir)
            .map_err(|e| format!("无法访问系统废纸篓: {e}"))?;
        let base_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video.mp4");
        let mut dest = trash_dir.join(base_name);
        if dest.exists() {
            let nanos = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            dest = trash_dir.join(format!("{nanos}_{base_name}"));
        }
        std::fs::rename(&target, &dest).map_err(|e| format!("移入废纸篓失败: {e}"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android", target_os = "ios")))]
    {
        let target = PathBuf::from(trimmed);
        if !target.is_file() {
            return Err("原片文件不存在或已被移除".into());
        }
        if let Some(out_raw) = guard_output_path.map(str::trim).filter(|s| !s.is_empty()) {
            if target == Path::new(out_raw) {
                return Err("原片路径与导出成片路径相同，已阻止删除".into());
            }
        }
        let mut cmd = std::process::Command::new("gio");
        cmd.arg("trash").arg(&target);
        if matches!(cmd.status(), Ok(st) if st.success()) {
            return Ok(());
        }
        let trash_base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .ok_or_else(|| "无法定位桌面回收站目录，已阻止直接删除原片".to_string())?
            .join("Trash");
        let files_dir = trash_base.join("files");
        let info_dir = trash_base.join("info");
        std::fs::create_dir_all(&files_dir)
            .and_then(|_| std::fs::create_dir_all(&info_dir))
            .map_err(|e| format!("创建桌面回收站目录失败: {e}"))?;
        let base_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video.mp4");
        let mut trash_name = base_name.to_string();
        if files_dir.join(&trash_name).exists() || info_dir.join(format!("{trash_name}.trashinfo")).exists() {
            let nanos = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            trash_name = format!("{nanos}_{base_name}");
        }
        let abs = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
        let info_content = format!(
            "[Trash Info]\nPath={}\nDeletionDate=1970-01-01T00:00:00\n",
            abs.to_string_lossy()
        );
        std::fs::write(info_dir.join(format!("{trash_name}.trashinfo")), info_content)
            .map_err(|e| format!("写入回收站元数据失败: {e}"))?;
        std::fs::rename(&target, files_dir.join(&trash_name))
            .map_err(|e| format!("移入桌面回收站失败（不会直接永久删除）: {e}"))
    }
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("tg://"))
    {
        return Err("仅允许打开 http(s):// 或 tg:// 链接".into());
    }
    open_with_os_default(trimmed)
}

#[cfg(target_os = "windows")]
pub fn get_disk_free_bytes(path_str: &str) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    let mut target = Path::new(path_str);
    while !target.exists() {
        let Some(parent) = target.parent() else {
            break;
        };
        target = parent;
    }
    let query_path = if target.exists() {
        target.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(r"C:\"))
    };

    let wide: Vec<u16> = query_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok != 0 {
        avail
    } else {
        0
    }
}

#[cfg(not(target_os = "windows"))]
pub fn get_disk_free_bytes(_path_str: &str) -> u64 {
    0
}

pub const LOCAL_IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "avif", "heic", "heif"];

pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .is_some_and(|ext| LOCAL_IMAGE_EXTS.contains(&ext.as_str()))
}

pub fn probe_image_dimensions_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        if &bytes[12..16] == b"VP8X" {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        } else if &bytes[12..16] == b"VP8L" && bytes[20] == 0x2F {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            return Some((w, h));
        } else if &bytes[12..16] == b"VP8 "
            && bytes[23] == 0x9D
            && bytes[24] == 0x01
            && bytes[25] == 0x2A
        {
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
    }
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut pos = 2usize;
        while pos + 3 < bytes.len() {
            while pos < bytes.len() && bytes[pos] != 0xFF {
                pos += 1;
            }
            while pos < bytes.len() && bytes[pos] == 0xFF {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let marker = bytes[pos];
            pos += 1;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
                continue;
            }
            if pos + 2 > bytes.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            if seg_len < 2 || pos + seg_len > bytes.len() {
                break;
            }
            if matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            ) && pos + 7 <= bytes.len()
            {
                let h = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
            pos += seg_len;
        }
    }
    None
}

pub fn probe_image_dimensions(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 65536];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    probe_image_dimensions_bytes(&buf)
}

#[allow(dead_code)]
pub fn parse_boss_hotkey(spec: &str) -> Option<(u32, u32)> {
    let trimmed = spec.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("off")
    {
        return None;
    }
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_NOREPEAT: u32 = 0x4000;

    let parts: Vec<&str> = trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let mut mods = MOD_NOREPEAT;
    for &p in &parts[..parts.len() - 1] {
        match p.to_ascii_lowercase().as_str() {
            "alt" => mods |= MOD_ALT,
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "shift" => mods |= MOD_SHIFT,
            _ => return None,
        }
    }
    if (mods & (MOD_ALT | MOD_CONTROL | MOD_SHIFT)) == 0 {
        return None;
    }
    let key_part = parts[parts.len() - 1];
    let upper = key_part.to_ascii_uppercase();
    let vk: u32 = if upper.len() == 1 {
        let ch = upper.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            ch as u32
        } else if ch == b'`' {
            0xC0
        } else {
            return None;
        }
    } else if let Some(num) = upper.strip_prefix('F').and_then(|s| s.parse::<u32>().ok()) {
        if (1..=12).contains(&num) {
            0x70 + (num - 1)
        } else {
            return None;
        }
    } else {
        match upper.as_str() {
            "BACKQUOTE" | "OEM_3" | "TILDE" => 0xC0,
            "SPACE" => 0x20,
            "ESC" | "ESCAPE" => 0x1B,
            _ => return None,
        }
    };
    Some((mods, vk))
}

#[cfg(target_os = "windows")]
pub struct BossHotkeyController {
    thread_id: u32,
    desired: std::sync::Arc<std::sync::Mutex<Option<(u32, u32)>>>,
}

#[cfg(target_os = "windows")]
impl BossHotkeyController {
    pub fn spawn<F>(initial_spec: &str, mut on_trigger: F) -> Self
    where
        F: FnMut() + Send + 'static,
    {
        use std::ffi::c_void;
        use std::sync::{Arc, Mutex};

        const WM_HOTKEY: u32 = 0x0312;
        const WM_QUIT: u32 = 0x0012;
        const WM_APP_REBIND: u32 = 0x8001;
        const HOTKEY_ID: i32 = 1;

        #[repr(C)]
        struct Win32Point {
            x: i32,
            y: i32,
        }
        #[repr(C)]
        struct Win32Msg {
            hwnd: *mut c_void,
            message: u32,
            w_param: usize,
            l_param: isize,
            time: u32,
            pt: Win32Point,
        }

        #[link(name = "user32")]
        extern "system" {
            fn RegisterHotKey(hwnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
            fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
            fn PeekMessageW(
                lp_msg: *mut Win32Msg,
                hwnd: *mut c_void,
                w_msg_filter_min: u32,
                w_msg_filter_max: u32,
                w_remove_msg: u32,
            ) -> i32;
            fn GetMessageW(
                lp_msg: *mut Win32Msg,
                hwnd: *mut c_void,
                w_msg_filter_min: u32,
                w_msg_filter_max: u32,
            ) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThreadId() -> u32;
        }

        let desired = Arc::new(Mutex::new(parse_boss_hotkey(initial_spec)));
        let desired_thread = Arc::clone(&desired);
        let (tx, rx) = std::sync::mpsc::sync_channel::<u32>(1);

        std::thread::Builder::new()
            .name("tp-boss-hotkey".into())
            .spawn(move || unsafe {
                let mut msg: Win32Msg = std::mem::zeroed();
                let _ = PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 0);
                let tid = GetCurrentThreadId();
                let _ = tx.send(tid);

                let mut registered = false;
                let apply_bind = |reg: &mut bool| {
                    if *reg {
                        let _ = UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID);
                        *reg = false;
                    }
                    if let Some((mods, vk)) = desired_thread.lock().ok().and_then(|g| *g) {
                        if RegisterHotKey(std::ptr::null_mut(), HOTKEY_ID, mods, vk) != 0 {
                            *reg = true;
                        }
                    }
                };

                apply_bind(&mut registered);
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    if msg.message == WM_HOTKEY && msg.w_param == HOTKEY_ID as usize {
                        on_trigger();
                    } else if msg.message == WM_APP_REBIND {
                        apply_bind(&mut registered);
                    } else if msg.message == WM_QUIT {
                        break;
                    }
                }
                if registered {
                    let _ = UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID);
                }
            })
            .ok();

        let thread_id = rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
        Self { thread_id, desired }
    }

    pub fn update_hotkey(&self, spec: &str) {
        let next = parse_boss_hotkey(spec);
        if let Ok(mut g) = self.desired.lock() {
            if *g == next {
                return;
            }
            *g = next;
        }
        if self.thread_id != 0 {
            #[link(name = "user32")]
            extern "system" {
                fn PostThreadMessageW(
                    id_thread: u32,
                    msg: u32,
                    w_param: usize,
                    l_param: isize,
                ) -> i32;
            }
            const WM_APP_REBIND: u32 = 0x8001;
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_APP_REBIND, 0, 0);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub struct BossHotkeyController;

#[cfg(not(target_os = "windows"))]
impl BossHotkeyController {
    pub fn spawn<F>(_initial_spec: &str, _on_trigger: F) -> Self
    where
        F: FnMut() + Send + 'static,
    {
        Self
    }

    pub fn update_hotkey(&self, _spec: &str) {}
}

#[cfg(target_os = "windows")]
pub struct SingleInstanceGuard(*mut std::ffi::c_void);

#[cfg(target_os = "windows")]
unsafe impl Send for SingleInstanceGuard {}

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        extern "system" {
            fn CloseHandle(h_object: *mut std::ffi::c_void) -> i32;
        }
        if !self.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

#[cfg(target_os = "windows")]
pub fn acquire_single_instance_or_wake<F>(event_name: &str, mut on_wake: F) -> Option<SingleInstanceGuard>
where
    F: FnMut() + Send + 'static,
{
    use std::ffi::c_void;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const EVENT_MODIFY_STATE: u32 = 0x0002;
    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn OpenEventW(dw_desired_access: u32, b_inherit_handle: i32, lp_name: *const u16) -> *mut c_void;
        fn SetEvent(h_event: *mut c_void) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    let wide = encode_utf16_z(event_name).ok()?;
    let handle = unsafe { CreateEventW(std::ptr::null_mut(), 0, 0, wide.as_ptr()) };
    if handle.is_null() {
        return Some(SingleInstanceGuard(std::ptr::null_mut()));
    }
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
            let existing = OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr());
            if !existing.is_null() {
                let _ = SetEvent(existing);
                let _ = CloseHandle(existing);
            }
        }
        return None;
    }

    let wait_handle = handle as usize;
    std::thread::Builder::new()
        .name("tp-single-wake".into())
        .spawn(move || {
            let h = wait_handle as *mut c_void;
            loop {
                let rc = unsafe { WaitForSingleObject(h, INFINITE) };
                if rc == WAIT_OBJECT_0 {
                    on_wake();
                } else {
                    break;
                }
            }
        })
        .ok();

    Some(SingleInstanceGuard(handle))
}

#[cfg(not(target_os = "windows"))]
pub struct SingleInstanceGuard;

#[cfg(not(target_os = "windows"))]
pub fn acquire_single_instance_or_wake<F>(_event_name: &str, _on_wake: F) -> Option<SingleInstanceGuard>
where
    F: FnMut() + Send + 'static,
{
    Some(SingleInstanceGuard)
}

#[allow(dead_code)]
pub fn read_home_dc(data_dir: &Path) -> u8 {
    let Ok(raw) = core_ports::fs_persist::read_protected_secret_bytes(&data_dir.join("mtproto_session.json")) else {
        return 5;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return 5;
    };
    val.get("home_dc")
        .and_then(|v| v.as_u64())
        .map(|n| (n as u8).clamp(1, 5))
        .unwrap_or(5)
}

/// 读取 `<download_dir>/<file_name>.resume.json` 并降采样为 N 格真实分片位图
pub fn read_resume_bitmap(
    download_dir: &str,
    file_name: &str,
    cells: usize,
) -> Option<ResumeBitmapInfo> {
    let dir = Path::new(download_dir);
    let resume_path = dir.join(format!("{file_name}.resume.json"));
    let txt = std::fs::read_to_string(&resume_path).ok()?;
    let m: DiskResumeManifest = serde_json::from_str(&txt).ok()?;
    if m.done.is_empty() || m.total_bytes == 0 {
        return None;
    }

    let total_chunks = m.done.len();
    let done_chunks = m.done.iter().filter(|&&b| b).count();
    let last_idx = total_chunks.saturating_sub(1);
    let mut completed_bytes = 0u64;
    for (idx, &is_done) in m.done.iter().enumerate() {
        if is_done {
            if idx == last_idx {
                let prev = (idx * m.chunk_size) as u64;
                completed_bytes += m.total_bytes.saturating_sub(prev);
            } else {
                completed_bytes += m.chunk_size as u64;
            }
        }
    }
    completed_bytes = completed_bytes.min(m.total_bytes);

    let cell_count = cells.clamp(24, 384);
    let mut grid = Vec::with_capacity(cell_count);
    for c in 0..cell_count {
        let start = c * total_chunks / cell_count;
        let end = ((c + 1) * total_chunks / cell_count)
            .max(start + 1)
            .min(total_chunks);
        let all_done = m.done[start..end].iter().all(|&b| b);
        let any_done = m.done[start..end].iter().any(|&b| b);
        grid.push(if all_done {
            2 // 完整完成
        } else if any_done {
            1 // 部分分片完成
        } else {
            0 // 未下载
        });
    }

    Some(ResumeBitmapInfo {
        total_chunks,
        done_chunks,
        completed_bytes,
        total_bytes: m.total_bytes,
        cells: grid,
    })
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::{
        build_explorer_select_raw_arg, check_local_files_meta, encode_utf16_z,
        normalize_windows_path, trash_local_file,
    };
    use std::path::Path;

    #[test]
    fn windows_os_open_rejects_control_chars_and_null_terminates() {
        assert!(encode_utf16_z("https://example.com/?a=1&b=2").is_ok());
        let w = encode_utf16_z("hello").unwrap();
        assert_eq!(w.last().copied(), Some(0));
        assert!(encode_utf16_z("bad\0target").is_err());
        assert!(encode_utf16_z("bad\r\ntarget").is_err());
    }

    #[test]
    fn windows_reveal_path_normalization_handles_spaces_commas_and_verbatim_prefix() {
        let p = normalize_windows_path(r"\\?\D:/Videos/中文 目录, 1/test clip.mp4");
        assert_eq!(p, Path::new(r"D:\Videos\中文 目录, 1\test clip.mp4"));
        let arg = build_explorer_select_raw_arg(&p);
        assert_eq!(arg, "/select,\"D:\\Videos\\中文 目录, 1\\test clip.mp4\"");
        assert!(!arg.starts_with("\"/select"));
    }

    #[test]
    fn trash_local_file_rejects_missing_and_same_output_path() {
        assert!(trash_local_file(r"Z:\__telepulse_definitely_missing__\none.mp4", None).is_err());

        let tmp = std::env::temp_dir().join(format!(
            "telepulse_next_trash_guard_{}.mp4",
            std::process::id()
        ));
        std::fs::write(&tmp, b"dummy").unwrap();
        let p_str = tmp.to_string_lossy().to_string();
        let alt_str = format!(r"\\?\{}", p_str.replace('\\', "/"));
        let res = trash_local_file(&p_str, Some(&alt_str));
        let _ = std::fs::remove_file(&tmp);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("相同"));
    }

    #[test]
    fn check_local_files_meta_detects_present_and_deleted_files() {
        let tmp = std::env::temp_dir().join(format!(
            "telepulse_next_meta_probe_{}.mp4",
            std::process::id()
        ));
        // POSIX 文件名末尾的空格是路径的一部分。
        #[cfg(not(target_os = "windows"))]
        let tmp = tmp.with_extension("mp4 ");
        std::fs::write(&tmp, b"hello-video").unwrap();
        let tmp_str = tmp.to_string_lossy().to_string();
        let res1 = check_local_files_meta(&[
            tmp_str.clone(),
            r"Z:\__telepulse_definitely_missing__\none.mp4".to_string(),
            "   ".to_string(),
        ]);
        assert_eq!(res1.len(), 3);
        assert!(res1[0].exists);
        assert!(!res1[0].missing_confirmed);
        assert_eq!(res1[0].size_bytes, 11);
        assert!(res1[0].modified_ms > 0);
        assert!(!res1[1].exists);
        assert!(res1[1].missing_confirmed);
        assert!(!res1[2].exists);
        assert!(res1[2].missing_confirmed);

        let _ = std::fs::remove_file(&tmp);
        let res2 = check_local_files_meta(&[tmp_str]);
        assert!(!res2[0].exists);
        assert!(res2[0].missing_confirmed);
    }

    #[test]
    fn probe_image_dimensions_parses_png_gif_bmp_webp_and_jpeg() {
        use super::{parse_boss_hotkey, probe_image_dimensions_bytes};

        let mut png = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1280u32.to_be_bytes());
        png.extend_from_slice(&720u32.to_be_bytes());
        assert_eq!(probe_image_dimensions_bytes(&png), Some((1280, 720)));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&640u16.to_le_bytes());
        gif.extend_from_slice(&480u16.to_le_bytes());
        assert_eq!(probe_image_dimensions_bytes(&gif), Some((640, 480)));

        let mut bmp = vec![0u8; 26];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[18..22].copy_from_slice(&800i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-600i32).to_le_bytes());
        assert_eq!(probe_image_dimensions_bytes(&bmp), Some((800, 600)));

        let mut webp = vec![0u8; 30];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..16].copy_from_slice(b"WEBPVP8X");
        let wm1 = 1919u32.to_le_bytes();
        let hm1 = 1079u32.to_le_bytes();
        webp[24..27].copy_from_slice(&wm1[0..3]);
        webp[27..30].copy_from_slice(&hm1[0..3]);
        assert_eq!(probe_image_dimensions_bytes(&webp), Some((1920, 1080)));

        let jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x06, 0x4A, 0x46, 0x49, 0x46, 0xFF, 0xC0, 0x00, 0x0B,
            0x08, 0x03, 0x00, 0x04, 0x00, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9,
        ];
        assert_eq!(probe_image_dimensions_bytes(&jpeg), Some((1024, 768)));

        assert_eq!(parse_boss_hotkey("Alt+Q"), Some((0x4001, b'Q' as u32)));
        assert_eq!(
            parse_boss_hotkey("Ctrl+Shift+H"),
            Some((0x4006, b'H' as u32))
        );
        assert_eq!(parse_boss_hotkey("Alt+Backquote"), Some((0x4001, 0xC0)));
        assert_eq!(parse_boss_hotkey("none"), None);
    }
}
