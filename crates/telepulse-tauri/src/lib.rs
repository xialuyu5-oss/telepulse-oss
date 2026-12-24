//! `telepulse-tauri`: 基于 Tauri v2 的 TelePulse 开源精简版跨端应用（Windows / macOS / Linux / Android / iOS）。

mod cache_ops;
mod daily_quota;
mod diag_log;
mod local_media;
mod multi_platform;
mod state;
mod system_ops;

use diag_log::DiagLogEntry;

use cache_ops::{
    acquire_file_lifecycle_lock, cleanup_orphaned_staging_files, clear_app_cache_with_atomic_claim,
    export_file_to_public_media, normalize_path_key, same_authorized_file, scan_cache_stats,
    CacheClearResult, CacheProtectionSet, CacheStatsPayload,
};
use core_bus::{DownloadPhase, EngineEvent, TransferProgress};
use core_memory::{MemoryPressureLevel, MemoryTelemetry};
use core_ports::{
    AuthState, ClientFormFactor, ComplianceMode, MediaDescriptor, MediaId, PortError,
    ProtectionPolicy, TelegramLink, VideoStreamMeta,
};
use daily_quota::{canonical_video_key, DailyQuotaSnapshot, DailyQuotaVault};
use ffi_bridge::{
    format_title_stem_with_ellipsis, split_known_video_ext, JoinedChatSummary,
    SavedConnectionConfig, SavedTelegramAccount, TelePulseRuntime, TelegramConfig,
    MAX_DISPLAY_TITLE_CHARS, MAX_TITLE_STEM_CHARS,
};
use local_media::{media_bucket_key, LocalMediaServer};
use multi_platform::{ExternalDownloadManager, MultiPlatformStatus};
use serde::{Deserialize, Serialize};
use state::{
    build_target_dir_and_filename, clamp_oss_quality, create_exclusive_import_file, load_settings,
    save_settings, save_ui_state, try_load_ui_state, AppSettings, OwnedMediaRegistry,
    PersistedUiState,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use system_ops::{
    check_local_files_meta, detect_local_proxies, detect_players, get_disk_free_bytes,
    is_image_path, launch_player, open_external_url, open_with_os_default, probe_image_dimensions,
    read_resume_bitmap, reveal_in_explorer, test_proxy_connection, trash_local_file,
    BossHotkeyController, DetectedPlayer, DetectedProxy, LocalFileMeta, ProxyTestResult,
    ResumeBitmapInfo, LOCAL_IMAGE_EXTS,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

const APP_EDITION: &str = "oss";

const fn is_mobile_os() -> bool {
    cfg!(any(target_os = "android", target_os = "ios"))
}

const fn platform_os_name() -> &'static str {
    if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

const fn default_form_factor() -> ClientFormFactor {
    if is_mobile_os() {
        ClientFormFactor::MobileTouch
    } else {
        ClientFormFactor::DesktopMouse
    }
}

const MAX_CONCURRENT_STAGED_IMPORTS: usize = 8;
const STAGED_IMPORT_IDLE_TTL_SECS: u64 = 600;

struct StagedImportInner {
    path: PathBuf,
    file: Option<std::fs::File>,
    written: u64,
    total_bytes: u64,
    session_epoch: u64,
    last_active_unix: u64,
    finalizing: bool,
}

struct StagedImportSession {
    path: PathBuf,
    inner: Arc<Mutex<StagedImportInner>>,
}

fn unix_secs_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 清理超时闲置或来自已重载旧 WebView 代次的断开流式导入会话（释放句柄并回收暂存空间，修复 P1 #6 / 新 P2）。
fn gc_stale_staged_imports(state: &AppState, min_epoch: Option<u64>) {
    let now = unix_secs_now();
    let mut expired_entries: Vec<StagedImportSession> = Vec::new();
    {
        let mut map = state.staged_imports.lock().expect("staged_imports lock");
        let stale_keys: Vec<String> = map
            .iter()
            .filter_map(|(k, entry)| {
                let inner = entry.inner.lock().ok()?;
                let idle = now.saturating_sub(inner.last_active_unix);
                // 正常 finalizing 会话受 RAII 守卫保护且短暂存在；若极端异常残留超过 2 倍 TTL，仍允许安全回收避免永久占槽
                if inner.finalizing {
                    return (idle >= STAGED_IMPORT_IDLE_TTL_SECS * 2).then(|| k.clone());
                }
                let epoch_stale = min_epoch.is_some_and(|ep| inner.session_epoch < ep);
                let idle_stale = idle >= STAGED_IMPORT_IDLE_TTL_SECS;
                (epoch_stale || idle_stale).then(|| k.clone())
            })
            .collect();
        for k in stale_keys {
            if let Some(removed) = map.remove(&k) {
                expired_entries.push(removed);
            }
        }
    }
    for entry in expired_entries {
        if let Ok(mut inner) = entry.inner.lock() {
            inner.file.take();
        }
        if !entry.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&entry.path);
        }
    }
}

fn active_staged_import_keys(state: &AppState) -> HashSet<String> {
    let mut keys = HashSet::new();
    if let Ok(staged) = state.staged_imports.lock() {
        for sess in staged.values() {
            if !sess.path.as_os_str().is_empty() {
                keys.insert(normalize_path_key(&sess.path));
            }
        }
    }
    keys
}

/// 在调用方已持双层文件生命周期锁的前提下，O(1) 复核待删除导入文件是否仍在活跃分块上传或引用保护集中（修复 R7 P1 #3 & Arch #2）。
fn try_claim_in_locked_cache_clear(
    state: &AppState,
    protection: &CacheProtectionSet,
    path: &Path,
) -> bool {
    let key = normalize_path_key(path);
    if active_staged_import_keys(state).contains(&key) {
        return false;
    }
    if protection.referenced_local_paths.contains(&key) {
        return false;
    }
    std::fs::remove_file(path).is_ok()
}

/// 流式/字节导入槽位 RAII 清理守卫：无论中间哪个 `?` 返回错误（含 `register_media` 写盘失败），
/// 离开作用域前必然自动移出 `staged_imports` 并清理未发布的暂存文件，杜绝占死 8 会话槽位（修复 P1 #6）。
struct StagedImportSlotGuard<'a> {
    state: &'a AppState,
    upload_id: String,
    cleanup_path: Option<PathBuf>,
    armed: bool,
}

impl<'a> StagedImportSlotGuard<'a> {
    fn new(state: &'a AppState, upload_id: String, cleanup_path: Option<PathBuf>) -> Self {
        Self {
            state,
            upload_id,
            cleanup_path,
            armed: true,
        }
    }

    fn set_cleanup_path(&mut self, path: PathBuf) {
        self.cleanup_path = Some(path);
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.cleanup_path = None;
    }
}

impl Drop for StagedImportSlotGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let removed = self
            .state
            .staged_imports
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&self.upload_id));
        if let Some(sess) = removed {
            if let Ok(mut inner) = sess.inner.lock() {
                inner.file.take();
            }
            if !sess.path.as_os_str().is_empty() {
                let _ = std::fs::remove_file(&sess.path);
            }
        }
        if let Some(ref p) = self.cleanup_path {
            if !p.as_os_str().is_empty() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

struct AppState {
    runtime: TelePulseRuntime,
    media_server: LocalMediaServer,
    ext_downloads: ExternalDownloadManager,
    daily_quota: Arc<DailyQuotaVault>,
    video_key_index: Mutex<HashMap<String, String>>,
    owned_media: Arc<OwnedMediaRegistry>,
    /// 导入暂存发布/登记交接与缓存清理删除共享的临界锁（修复 P1 #6 / P2-07）
    file_lifecycle_lock: Arc<Mutex<()>>,
    user_picked_paths: Mutex<HashSet<PathBuf>>,
    staged_imports: Mutex<HashMap<String, StagedImportSession>>,
    next_upload_seq: std::sync::atomic::AtomicU64,
    data_dir: PathBuf,
    default_download_dir: String,
    settings: Mutex<AppSettings>,
    ui_session_counter: std::sync::atomic::AtomicU64,
    ui_save_lock: tokio::sync::Mutex<(u64, u64)>,
    ui_state_frozen: AtomicBool,
    next_download_run_id: std::sync::atomic::AtomicU64,
    active_download_runs: Mutex<HashMap<String, u64>>,
    /// Telegram 恢复/引用刷新解析阶段的共享取消令牌（覆盖 resolve 到下载启动全链路，修复 P1 #5 / P1-09）
    tg_pre_download_cancels: Mutex<HashMap<String, (u64, CancellationToken)>>,
    active_tg_target_ids: Mutex<HashMap<String, (u64, String)>>,
    thumb_sem: Arc<tokio::sync::Semaphore>,
    boss_hotkey: BossHotkeyController,
    is_boss_hidden: AtomicBool,
}

fn resolve_active_download_dir(state: &AppState) -> String {
    let from_settings = state
        .settings
        .lock()
        .expect("settings lock")
        .download_dir
        .clone();
    if !from_settings.trim().is_empty() {
        return from_settings;
    }
    state
        .runtime
        .load_saved_config()
        .map(|c| c.download_dir)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| state.default_download_dir.clone())
}

fn ensure_authorized_local_path(state: &AppState, raw_path: &str) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("路径为空".into());
    }
    let p = Path::new(trimmed);
    let canon = std::fs::canonicalize(p)
        .map_err(|_| format!("未找到目标文件或目录: {trimmed}"))?;

    let dl_dir = resolve_active_download_dir(state);
    let dl_path = PathBuf::from(&dl_dir);
    let def_dl_path = PathBuf::from(&state.default_download_dir);

    for root in [&dl_path, &def_dl_path, &state.data_dir] {
        if let Ok(root_canon) = std::fs::canonicalize(root) {
            if canon == root_canon || canon.starts_with(&root_canon) {
                return Ok(canon);
            }
        }
    }

    if state.owned_media.contains_canonical_path(&canon) {
        return Ok(canon);
    }

    let picked_ok = state
        .user_picked_paths
        .lock()
        .expect("user_picked_paths lock")
        .iter()
        .any(|picked| picked == &canon || same_authorized_file(picked, &canon));
    if picked_ok {
        return Ok(canon);
    }

    Err("安全拦截：仅允许操作下载、应用数据或经用户显式选择的本地文件".into())
}

fn is_external_media_id(media_id: &str) -> bool {
    media_id.starts_with("ext:") || media_id.starts_with("direct:") || media_id.starts_with("hls:")
}

#[derive(Debug, Clone, Serialize)]
struct ImportedLocalMediaPayload {
    descriptor: MediaDescriptor,
    local_path: String,
    cover_url: Option<String>,
    owned_media_seq: u64,
    #[serde(default)]
    managed_copy: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ThumbnailReadyPayload {
    media_id: String,
    thumb_url: String,
}

#[derive(Debug, Clone, Serialize)]
struct StreamPlaybackPayload {
    stream_url: String,
    mode: String,
    local_ready: bool,
}

async fn resolve_effective_proxy(state: &AppState) -> Option<String> {
    if let Some(p) = state.runtime.load_saved_config().and_then(|c| c.proxy_url) {
        if !p.trim().is_empty() {
            return Some(p);
        }
    }
    let proxies = detect_local_proxies().await;
    proxies
        .into_iter()
        .next()
        .map(|p| format!("{}://{}:{}", p.protocol, p.host, p.port))
}

#[derive(Debug, Clone, Serialize)]
struct AuthEventPayload {
    state: AuthState,
    home_dc: u8,
    saved_accounts: Vec<SavedTelegramAccount>,
    auth_epoch: u64,
}

#[derive(Debug, Clone, Serialize)]
struct BootstrapPayload {
    edition: String,
    platform_os: String,
    is_mobile: bool,
    ui_session_epoch: u64,
    owned_media_seq: u64,
    #[serde(default)]
    managed_copy_ids: Vec<String>,
    auth_state: AuthState,
    home_dc: u8,
    saved_accounts: Vec<SavedTelegramAccount>,
    auth_epoch: u64,
    saved_config: Option<SavedConnectionConfig>,
    bridge_addr: String,
    local_media_addr: String,
    memory: MemoryTelemetry,
    concurrency: (usize, usize),
    settings: AppSettings,
    ui_state: PersistedUiState,
    ui_state_load_error: Option<String>,
    detected_proxies: Vec<DetectedProxy>,
    detected_players: Vec<DetectedPlayer>,
    disk_free_bytes: u64,
    cover_urls: HashMap<String, String>,
    local_paths: HashMap<String, String>,
    multi_platform: MultiPlatformStatus,
    quota: DailyQuotaSnapshot,
}

#[derive(Debug, Clone, Serialize)]
struct DownloadFinishedPayload {
    media_id: String,
    path: String,
    size_bytes: u64,
    thumb_url: Option<String>,
    owned_media_seq: u64,
}

#[derive(Debug, Clone, Serialize)]
struct DownloadFailedPayload {
    media_id: String,
    paused_or_cancelled: bool,
    error: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ConnectRequest {
    api_id: i32,
    api_hash: String,
    proxy_url: Option<String>,
    download_dir: String,
}

fn is_file_reference_expired_msg(msg: &str) -> bool {
    msg.contains("FILE_REFERENCE_EXPIRED")
        || msg.contains("FILE_REFERENCE_INVALID")
        || msg.contains("FILE_REFERENCE_EMPTY")
}

fn extract_tg_msg_id(media_id: &str) -> Option<i64> {
    let rest = media_id.strip_prefix("tg:live_")?;
    let mut parts = rest.split('_');
    let _chat_id = parts.next()?;
    parts.next()?.parse::<i64>().ok()
}

fn disambiguated_file_name(file_name: &str, msg_id: i64) -> String {
    if msg_id <= 0 {
        return file_name.to_string();
    }
    match file_name.rfind('.') {
        Some(idx) if idx > 0 => format!("{}_msg{}{}", &file_name[..idx], msg_id, &file_name[idx..]),
        _ => format!("{file_name}_msg{msg_id}"),
    }
}

fn format_port_error(err: PortError) -> String {
    match err {
        PortError::AuthRequired(msg) => format!("AUTH_REQUIRED::{msg}"),
        PortError::ComplianceBlocked(e) => format!("COMPLIANCE_BLOCKED::{e}"),
        PortError::InvalidLink(e) => format!("INVALID_LINK::{e}"),
        PortError::NotFound(msg) => format!("NOT_FOUND::{msg}"),
        PortError::Engine(msg) => msg,
    }
}

fn is_builtin_demo(desc: &MediaDescriptor) -> bool {
    matches!(
        desc.media_id.0.as_str(),
        "tg:public_open_cinema_1042" | "tg:protected_209918231_312"
    )
}

/* ——— 窗口控制（桌面端生效，移动端安全空实现） ——— */

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn win_minimize(window: tauri::WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
fn win_minimize() -> Result<(), String> {
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn win_toggle_maximize(window: tauri::WebviewWindow) -> Result<bool, String> {
    let maximized = window.is_maximized().map_err(|e| e.to_string())?;
    if maximized {
        window.unmaximize().map_err(|e| e.to_string())?;
        Ok(false)
    } else {
        window.maximize().map_err(|e| e.to_string())?;
        Ok(true)
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
fn win_toggle_maximize() -> Result<bool, String> {
    Ok(false)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn win_close(window: tauri::WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
fn win_close() -> Result<(), String> {
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn win_is_maximized(window: tauri::WebviewWindow) -> Result<bool, String> {
    window.is_maximized().map_err(|e| e.to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
fn win_is_maximized() -> Result<bool, String> {
    Ok(false)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn show_and_focus_main_window(app: &AppHandle) {
    if let Some(st) = app.try_state::<Arc<AppState>>() {
        st.is_boss_hidden.store(false, Ordering::SeqCst);
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let _ = app.emit("telepulse://boss-hide", false);
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn toggle_boss_hide_window(app: &AppHandle) -> bool {
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(st) = app.try_state::<Arc<AppState>>() {
            st.is_boss_hidden.store(false, Ordering::SeqCst);
        }
        let _ = app.emit("telepulse://boss-hide", true);
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.minimize();
        }
        false
    }
    #[cfg(target_os = "windows")]
    {
        let currently_hidden = app
            .try_state::<Arc<AppState>>()
            .map(|s| s.is_boss_hidden.load(Ordering::SeqCst))
            .unwrap_or_else(|| {
                app.get_webview_window("main")
                    .and_then(|w| w.is_visible().ok())
                    .map(|v| !v)
                    .unwrap_or(false)
            });
        if currently_hidden {
            show_and_focus_main_window(app);
            false
        } else {
            if let Some(st) = app.try_state::<Arc<AppState>>() {
                st.is_boss_hidden.store(true, Ordering::SeqCst);
            }
            let _ = app.emit("telepulse://boss-hide", true);
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.hide();
            }
            true
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn win_boss_hide(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<bool, String> {
    #[cfg(not(target_os = "windows"))]
    {
        state.is_boss_hidden.store(false, Ordering::SeqCst);
        let _ = app.emit("telepulse://boss-hide", true);
        if let Some(win) = app.get_webview_window("main") {
            win.minimize().map_err(|e| e.to_string())?;
        }
        Ok(false)
    }
    #[cfg(target_os = "windows")]
    {
        state.is_boss_hidden.store(true, Ordering::SeqCst);
        let _ = app.emit("telepulse://boss-hide", true);
        if let Some(win) = app.get_webview_window("main") {
            win.hide().map_err(|e| e.to_string())?;
        }
        Ok(true)
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
fn win_boss_hide() -> Result<bool, String> {
    Ok(false)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn win_set_privacy_title(
    window: tauri::WebviewWindow,
    private_mode: bool,
) -> Result<(), String> {
    let title = if private_mode {
        "Workspace Notes"
    } else {
        "TelePulse OSS"
    };
    window.set_title(title).map_err(|e| e.to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
fn win_set_privacy_title(_private_mode: bool) -> Result<(), String> {
    Ok(())
}

/* ——— 初始化、配置与磁盘信息 ——— */

/// 读取 MTProto 原生完成台账中记录的已验证文件路径集合（用于旧版安全迁移，绝不将整个共享下载目录整体授权，修复 P1-07）。
fn load_verified_mtproto_completed_paths(data_dir: &Path) -> HashSet<String> {
    let idx_path = data_dir.join("mtproto_completed_index.json");
    let Ok(raw) = std::fs::read_to_string(&idx_path) else {
        return HashSet::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return HashSet::new();
    };
    let mut set = HashSet::new();
    if let Some(obj) = val.as_object() {
        for (path_key, _) in obj {
            set.insert(normalize_path_key(Path::new(path_key)));
        }
    }
    set
}

/// 仅在应用启动（`get_bootstrap_state`）时执行一次受限旧数据迁移：
/// 只采信应用私有 `data_dir/imports` 目录内的副本，或原生完成台账 `mtproto_completed_index.json` 中已验记录，
/// 绝不将用户配置的公共 `download_dir` / `export_dir` 整体视为授权范围（修复 P1-07 + 新 P2）。
fn migrate_legacy_ui_state_into_owned_media(
    data_dir: &Path,
    owned_media: &OwnedMediaRegistry,
    ui_state: &PersistedUiState,
) {
    let imports_dir = data_dir.join("imports");
    let verified_mtproto = load_verified_mtproto_completed_paths(data_dir);
    let mut active_ids: HashSet<String> = ui_state
        .media_items
        .iter()
        .map(|m| m.media_id.0.clone())
        .collect();
    for arch in ui_state.tg_account_archives.values() {
        for m in &arch.media_items {
            active_ids.insert(m.media_id.0.clone());
        }
    }

    let mut batch: Vec<(String, PathBuf, bool)> = Vec::new();
    let all_tasks = ui_state
        .tasks
        .iter()
        .chain(ui_state.tg_account_archives.values().flat_map(|a| a.tasks.iter()));
    for t in all_tasks {
        if let Some(ref lp) = t.local_path {
            if owned_media.resolve_path_for_media_id(&t.media_id).is_some() {
                continue;
            }
            let p = Path::new(lp);
            if !p.is_file() {
                continue;
            }
            let is_copy = cache_ops::is_direct_file_in_dir(p, &imports_dir);
            let is_verified_download = verified_mtproto.contains(&normalize_path_key(p));
            if is_copy || is_verified_download {
                batch.push((t.media_id.clone(), p.to_path_buf(), is_copy));
            }
        }
    }

    // 兼容旧版未写入 owned_media.json 的 `local:*` 副本：仅在存在缺失条目时单次枚举私有 `imports/`（O(F) 替代 O(M*F)，修复 Opt #4）
    let missing_local_ids: HashSet<&str> = active_ids
        .iter()
        .map(String::as_str)
        .filter(|id| id.starts_with("local:") && owned_media.resolve_path_for_media_id(id).is_none())
        .collect();
    if !missing_local_ids.is_empty() {
        if let Ok(rd) = std::fs::read_dir(&imports_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let key_hash = media_bucket_key(&p.to_string_lossy());
                let cand_id = format!("local:{}", &key_hash[..key_hash.len().min(16)]);
                if missing_local_ids.contains(cand_id.as_str()) {
                    batch.push((cand_id, p, true));
                }
            }
        }
    }

    if !batch.is_empty() {
        let _ = owned_media.migrate_legacy_entries_batch(batch);
    }
    let snap_seq = ui_state
        .owned_media_seq
        .unwrap_or(0)
        .min(owned_media.current_seq());
    owned_media.sync_active_library_ids(&active_ids, snap_seq);
}

#[tauri::command]
async fn get_bootstrap_state(state: State<'_, Arc<AppState>>) -> Result<BootstrapPayload, String> {
    let auth_snap = state.runtime.auth_snapshot();
    let auth_state = auth_snap.state;
    let home_dc = auth_snap.home_dc;
    let saved_accounts = auth_snap.saved_accounts;
    let auth_epoch = auth_snap.auth_epoch;
    let mut saved_config = state.runtime.load_saved_config();
    let download_dir = resolve_active_download_dir(&state);
    if let Some(ref mut cfg) = saved_config {
        cfg.download_dir = download_dir.clone();
    }

    let settings = state.settings.lock().expect("settings lock").clone();
    let (mut ui_state, ui_state_load_error) = match try_load_ui_state(&state.data_dir, &download_dir) {
        Ok(loaded) => {
            state.ui_state_frozen.store(false, std::sync::atomic::Ordering::SeqCst);
            (loaded, None)
        }
        Err(err) => {
            state.ui_state_frozen.store(true, std::sync::atomic::Ordering::SeqCst);
            (PersistedUiState::default(), Some(err))
        }
    };
    state
        .ext_downloads
        .warm_descriptor_hints(&ui_state.media_items);
    if ui_state_load_error.is_none() {
        migrate_legacy_ui_state_into_owned_media(&state.data_dir, &state.owned_media, &ui_state);
        if !state.owned_media.is_load_failed() {
            for t in &mut ui_state.tasks {
                if let Some(p) = state.owned_media.resolve_path_for_media_id(&t.media_id) {
                    t.local_path = Some(p.to_string_lossy().to_string());
                }
            }
            for arch in ui_state.tg_account_archives.values_mut() {
                for t in &mut arch.tasks {
                    if let Some(p) = state.owned_media.resolve_path_for_media_id(&t.media_id) {
                        t.local_path = Some(p.to_string_lossy().to_string());
                    }
                }
            }
        }
    }
    // 清理无硬链接卷拷贝发布中途断电可能残留的半成品标记（不影响任何既有成品）
    let _ = core_ports::fs_persist::cleanup_incomplete_copy_markers(Path::new(&download_dir));
    let _ = core_ports::fs_persist::cleanup_incomplete_copy_markers(&state.data_dir.join("imports"));

    let ui_session_epoch = state
        .ui_session_counter
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    {
        let mut cursor = state.ui_save_lock.lock().await;
        *cursor = (ui_session_epoch, 0);
    }
    // WebView 重新加载进入新代次时，自动回收上一个断开页面残留的未完成分块导入会话与崩溃遗留 staging 文件（修复 R6 #6 / 新 P2）
    gc_stale_staged_imports(&state, Some(ui_session_epoch));
    if let Ok(_lifecycle) = state.file_lifecycle_lock.lock() {
        if let Ok(_os_lifecycle) = acquire_file_lifecycle_lock(&state.data_dir) {
            let active_staged = active_staged_import_keys(&state);
            let _ = cleanup_orphaned_staging_files(&state.data_dir, 1800, &active_staged);
        }
    }

    let mut cover_urls = HashMap::new();
    let mut local_paths = HashMap::new();
    for m in &ui_state.media_items {
        let bucket = media_bucket_key(&m.media_id.0);
        let cache_dir = state.media_server.thumb_root().join(&bucket);
        if let Some(cover_name) = find_cached_cover(&cache_dir) {
            cover_urls.insert(
                m.media_id.0.clone(),
                state.media_server.thumb_url(&bucket, cover_name),
            );
        }
        if let Some(p) = state.owned_media.resolve_path_for_media_id(&m.media_id.0) {
            local_paths.insert(m.media_id.0.clone(), p.to_string_lossy().to_string());
        }
    }

    let data_dir_mp = state.data_dir.clone();
    let custom_yt_dlp = settings.custom_yt_dlp_path.clone();
    let (proxies, players, multi_platform) = tokio::join!(
        detect_local_proxies(),
        tokio::task::spawn_blocking(detect_players),
        tokio::task::spawn_blocking(move || multi_platform::detect_status(&data_dir_mp, &custom_yt_dlp))
    );
    let detected_players = players.unwrap_or_else(|_| detect_players());
    let multi_platform = multi_platform.unwrap_or(MultiPlatformStatus {
        available: false,
        yt_dlp_path: None,
        yt_dlp_version: None,
        ffmpeg_available: false,
        node_available: false,
        detected_browsers: Vec::new(),
    });
    let disk_free_bytes = get_disk_free_bytes(&download_dir);
    let quota = state.daily_quota.snapshot();

    let owned_media_seq = state.owned_media.current_seq();
    let managed_copy_ids = state.owned_media.managed_copy_media_ids();

    Ok(BootstrapPayload {
        edition: APP_EDITION.to_string(),
        platform_os: platform_os_name().to_string(),
        is_mobile: is_mobile_os(),
        ui_session_epoch,
        owned_media_seq,
        managed_copy_ids,
        auth_state,
        home_dc,
        saved_accounts,
        auth_epoch,
        saved_config,
        bridge_addr: state.runtime.bridge_addr().to_string(),
        local_media_addr: state.media_server.addr().to_string(),
        memory: state.runtime.memory_now(),
        concurrency: state.runtime.download_concurrency(),
        settings,
        ui_state,
        ui_state_load_error,
        detected_proxies: proxies,
        detected_players,
        disk_free_bytes,
        cover_urls,
        local_paths,
        multi_platform,
        quota,
    })
}

#[tauri::command]
async fn get_quota_status_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<DailyQuotaSnapshot, String> {
    Ok(state.daily_quota.snapshot())
}

async fn fetch_trusted_http_unix_time(state: &AppState) -> Option<u64> {
    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy_url) = resolve_effective_proxy(state).await {
        if let Ok(proxy) = reqwest::Proxy::all(&proxy_url) {
            builder = builder.proxy(proxy);
        }
    }
    let client = builder.build().ok()?;
    for url in [
        "https://www.cloudflare.com",
        "https://www.microsoft.com",
        "https://www.apple.com",
    ] {
        if let Ok(resp) = client.head(url).send().await {
            if let Some(date_hdr) = resp
                .headers()
                .get(reqwest::header::DATE)
                .and_then(|v| v.to_str().ok())
            {
                if let Some(ts) = daily_quota::parse_http_date_unix(date_hdr) {
                    return Some(ts);
                }
            }
        }
    }
    None
}

#[tauri::command]
async fn reset_daily_quota_vault_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<DailyQuotaSnapshot, String> {
    let trusted_unix = fetch_trusted_http_unix_time(&state).await;
    state.daily_quota.reset_damaged_ledger_with_trusted_time(trusted_unix)
}

#[tauri::command]
async fn get_multi_platform_status_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<MultiPlatformStatus, String> {
    let data_dir = state.data_dir.clone();
    let custom = state
        .settings
        .lock()
        .expect("settings lock")
        .custom_yt_dlp_path
        .clone();
    tokio::task::spawn_blocking(move || multi_platform::detect_status(&data_dir, &custom))
        .await
        .map_err(|e| format!("检测多平台解析引擎失败: {e}"))
}

#[tauri::command]
async fn get_diag_logs_cmd(
    limit: Option<usize>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<DiagLogEntry>, String> {
    let data_dir = state.data_dir.clone();
    let lim = limit.unwrap_or(120);
    tokio::task::spawn_blocking(move || diag_log::read_diag_logs(&data_dir, lim))
        .await
        .map_err(|e| format!("读取诊断日志失败: {e}"))
}

#[tauri::command]
async fn clear_diag_logs_cmd(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || diag_log::clear_diag_logs(&data_dir))
        .await
        .map_err(|e| format!("清空诊断日志失败: {e}"))?
}

#[tauri::command]
async fn open_diag_log_dir_cmd(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let data_dir = state.data_dir.clone();
    let log_path = tokio::task::spawn_blocking(move || diag_log::ensure_log_dir_and_file(&data_dir))
        .await
        .map_err(|e| format!("准备诊断日志目录失败: {e}"))??;
    reveal_in_explorer(&log_path.to_string_lossy())
}

#[tauri::command]
fn save_app_settings(
    mut settings: AppSettings,
    state: State<'_, Arc<AppState>>,
) -> Result<AppSettings, String> {
    settings.web_video_quality = clamp_oss_quality(&settings.web_video_quality).to_string();
    let max_tasks = settings.max_concurrent_tasks.clamp(1, 5);
    let workers = settings.workers_per_task.clamp(1, 16);
    let hotkey_spec = settings.boss_hotkey.clone();
    let mut guard = state.settings.lock().expect("settings lock");
    // R2-P2-08: 强制保留权威 download_dir，防止旧 settings 快照覆盖连接向导/目录选择器新设的目录
    settings.download_dir = guard.download_dir.clone();
    save_settings(&state.data_dir, &settings)?;
    *guard = settings.clone();
    drop(guard);
    state.runtime.set_download_concurrency(max_tasks, workers);
    state.ext_downloads.set_concurrency(max_tasks, workers);
    state.boss_hotkey.update_hotkey(&hotkey_spec);
    Ok(settings)
}

#[tauri::command]
async fn save_ui_state_cmd(
    ui_state: PersistedUiState,
    session_epoch: Option<u64>,
    revision: Option<u64>,
    owned_media_seq: Option<u64>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    if state.ui_state_frozen.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("ui_state.json 启动加载失败，已冻结覆盖写入以保护历史记录".into());
    }
    let mut cursor = state.ui_save_lock.lock().await;
    let (mut active_epoch, mut committed_rev) = *cursor;
    if let Some(ep) = session_epoch {
        if ep < active_epoch {
            return Ok(());
        }
        if ep > active_epoch {
            active_epoch = ep;
            committed_rev = 0;
        }
    }
    if let Some(rev) = revision {
        if rev <= committed_rev {
            return Ok(());
        }
    }

    // 严格以客户端构造本快照时已知的 `owned_media_seq` 为保护边界（未传入时保守取 0 保护全部新登记，修复 P2-07）
    let client_observed_seq = owned_media_seq
        .unwrap_or(0)
        .min(state.owned_media.current_seq());
    let data_dir = state.data_dir.clone();
    let owned_media = Arc::clone(&state.owned_media);
    let mut ui_clone = ui_state.clone();
    ui_clone.owned_media_seq = Some(client_observed_seq);
    tokio::task::spawn_blocking(move || save_ui_state(&data_dir, &ui_clone))
        .await
        .map_err(|e| format!("保存界面状态任务异常: {e}"))??;

    // 仅在磁盘落盘真正成功后推进版本号，且只同步既有登记条目的活跃展示位（绝不依据 UI 快照授予新归属，也绝不重复重写无变更账本，修复 P1-07 / P1-11 / P2-07 / 新 P2）
    if let Some(rev) = revision {
        committed_rev = rev;
    }
    *cursor = (active_epoch, committed_rev);
    let active_ids: HashSet<String> = ui_state
        .media_items
        .iter()
        .map(|m| m.media_id.0.clone())
        .collect();
    owned_media.sync_active_library_ids(&active_ids, client_observed_seq);
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn pick_directory(initial: Option<String>) -> Result<Option<String>, String> {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(dir) = initial {
        let p = Path::new(&dir);
        if p.exists() {
            dialog = dialog.set_directory(p);
        }
    }
    let picked = dialog.pick_folder().await;
    Ok(picked.map(|h| h.path().to_string_lossy().to_string()))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
async fn pick_directory(_initial: Option<String>) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn pick_executable(initial: Option<String>) -> Result<Option<String>, String> {
    let mut dialog = rfd::AsyncFileDialog::new().add_filter("可执行程序", &["exe"]);
    if let Some(p_str) = initial {
        let p = Path::new(&p_str);
        if let Some(parent) = p.parent() {
            if parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
    }
    let picked = dialog.pick_file().await;
    Ok(picked.map(|h| h.path().to_string_lossy().to_string()))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
async fn pick_executable(_initial: Option<String>) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn pick_cookies_file(initial: Option<String>) -> Result<Option<String>, String> {
    let mut dialog = rfd::AsyncFileDialog::new().add_filter("Cookies 文本文件", &["txt"]);
    if let Some(p_str) = initial {
        let p = Path::new(&p_str);
        if let Some(parent) = p.parent() {
            if parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
    }
    let picked = dialog.pick_file().await;
    Ok(picked.map(|h| h.path().to_string_lossy().to_string()))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
async fn pick_cookies_file(_initial: Option<String>) -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn pick_local_videos_cmd(
    initial: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<String>, String> {
    let mut exts = vec!["mp4", "mkv", "mov", "webm", "m4v", "avi", "ts", "flv"];
    exts.extend_from_slice(LOCAL_IMAGE_EXTS);
    let mut dialog = rfd::AsyncFileDialog::new().add_filter("视频与图片", &exts);
    if let Some(dir) = initial {
        let p = Path::new(&dir);
        if p.exists() {
            dialog = dialog.set_directory(p);
        }
    }
    let picked = dialog.pick_files().await.unwrap_or_default();
    let mut out = Vec::with_capacity(picked.len());
    if !picked.is_empty() {
        let mut guard = state
            .user_picked_paths
            .lock()
            .expect("user_picked_paths lock");
        for handle in picked {
            let canonical = std::fs::canonicalize(handle.path())
                .unwrap_or_else(|_| handle.path().to_path_buf());
            guard.insert(canonical);
            out.push(handle.path().to_string_lossy().to_string());
        }
    }
    Ok(out)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
async fn pick_local_videos_cmd(_initial: Option<String>) -> Result<Vec<String>, String> {
    Ok(Vec::new())
}

#[tauri::command]
fn check_local_files_meta_cmd(paths: Vec<String>) -> Vec<LocalFileMeta> {
    check_local_files_meta(&paths)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
async fn pick_local_video_cmd(
    initial: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    let mut exts = vec!["mp4", "mkv", "mov", "webm", "m4v", "avi"];
    exts.extend_from_slice(LOCAL_IMAGE_EXTS);
    let mut dialog = rfd::AsyncFileDialog::new().add_filter("视频与图片", &exts);
    if let Some(dir) = initial {
        let p = Path::new(&dir);
        if p.exists() {
            dialog = dialog.set_directory(p);
        }
    }
    let picked = dialog.pick_file().await;
    if let Some(ref handle) = picked {
        let canonical = std::fs::canonicalize(handle.path())
            .unwrap_or_else(|_| handle.path().to_path_buf());
        state
            .user_picked_paths
            .lock()
            .expect("user_picked_paths lock")
            .insert(canonical);
    }
    Ok(picked.map(|h| h.path().to_string_lossy().to_string()))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
async fn pick_local_video_cmd(_initial: Option<String>) -> Result<Option<String>, String> {
    Ok(None)
}

async fn build_imported_local_payload(
    state: &Arc<AppState>,
    path: &Path,
) -> Result<ImportedLocalMediaPayload, String> {
    if !path.is_file() {
        return Err(format!("未找到本地媒体文件: {}", path.display()));
    }
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("无法读取媒体文件信息: {e}"))?;
    let size_bytes = meta.len();
    let is_image = is_image_path(path);
    let raw_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(if is_image { "local_image.jpg" } else { "local_video.mp4" });
    let (raw_stem, ext) = split_known_video_ext(raw_name, if is_image { ".jpg" } else { ".mp4" });
    let title = if raw_stem.chars().count() > MAX_DISPLAY_TITLE_CHARS {
        let cut: String = raw_stem.chars().take(MAX_DISPLAY_TITLE_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else if raw_stem.trim().is_empty() {
        if is_image { "本地导入图片".to_string() } else { "本地导入视频".to_string() }
    } else {
        raw_stem.trim().to_string()
    };
    let clean_stem = format_title_stem_with_ellipsis(&title, MAX_TITLE_STEM_CHARS);
    let mime_type = match ext.to_ascii_lowercase().as_str() {
        ".mkv" => "video/x-matroska",
        ".mov" => "video/quicktime",
        ".webm" => "video/webm",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".png" => "image/png",
        ".webp" => "image/webp",
        ".gif" => "image/gif",
        ".bmp" => "image/bmp",
        ".avif" => "image/avif",
        ".heic" | ".heif" => "image/heic",
        _ if is_image => "image/jpeg",
        _ => "video/mp4",
    };

    let path_str = path.to_string_lossy().to_string();
    let key_hash = media_bucket_key(&path_str);
    let media_id = format!("local:{}", &key_hash[..key_hash.len().min(16)]);
    let playback_url = state.media_server.register_video(path.to_path_buf());

    if is_image {
        let (w, h) = probe_image_dimensions(path).unwrap_or((0, 0));
        let codec_label = ext.trim_start_matches('.').to_ascii_uppercase();
        let desc = MediaDescriptor {
            media_id: MediaId(media_id),
            tdlib_file_id: 0,
            chat_id: 0,
            message_id: 0,
            title,
            source_label: "本地导入".into(),
            original_link: String::new(),
            video: VideoStreamMeta {
                file_name: format!("{clean_stem}{ext}"),
                mime_type: mime_type.into(),
                file_size_bytes: size_bytes,
                duration_secs: 0,
                width: w,
                height: h,
                video_codec: if codec_label.is_empty() { "IMAGE".into() } else { codec_label },
                audio_codec: String::new(),
                supports_streaming: false,
                dc_id: 0,
            },
            protection: ProtectionPolicy {
                user_has_view_permission: true,
                can_be_saved: true,
                chat_has_protected_content: false,
                is_self_destructing: false,
            },
            media_album_id: None,
            loopback_stream_url: Some(playback_url.clone()),
        };
        return Ok(ImportedLocalMediaPayload {
            descriptor: desc,
            local_path: path_str,
            cover_url: Some(playback_url),
            owned_media_seq: state.owned_media.current_seq(),
            managed_copy: false,
        });
    }

    let bucket = media_bucket_key(&media_id);
    let cache_dir = state.media_server.thumb_root().join(&bucket);
    let cover_url = match local_media::extract_cover_frame(path, &cache_dir).await {
        Ok(cover_file) => Some(state.media_server.thumb_url(&bucket, &cover_file)),
        Err(_) => find_cached_cover(&cache_dir)
            .map(|c| state.media_server.thumb_url(&bucket, c)),
    };

    let desc = MediaDescriptor {
        media_id: MediaId(media_id),
        tdlib_file_id: 0,
        chat_id: 0,
        message_id: 0,
        title,
        source_label: "本地导入".into(),
        original_link: String::new(),
        video: VideoStreamMeta {
            file_name: format!("{clean_stem}{ext}"),
            mime_type: mime_type.into(),
            file_size_bytes: size_bytes,
            duration_secs: 0,
            width: 1920,
            height: 1080,
            video_codec: "H.264".into(),
            audio_codec: "AAC".into(),
            supports_streaming: true,
            dc_id: 0,
        },
        protection: ProtectionPolicy {
            user_has_view_permission: true,
            can_be_saved: true,
            chat_has_protected_content: false,
            is_self_destructing: false,
        },
        media_album_id: None,
        loopback_stream_url: Some(playback_url),
    };

    Ok(ImportedLocalMediaPayload {
        descriptor: desc,
        local_path: path_str,
        cover_url,
        owned_media_seq: state.owned_media.current_seq(),
        managed_copy: false,
    })
}

#[tauri::command]
async fn import_local_video_path_cmd(
    path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<ImportedLocalMediaPayload, String> {
    let raw_path = Path::new(path.trim());
    let canon = std::fs::canonicalize(raw_path)
        .map_err(|_| format!("未找到本地视频文件: {}", raw_path.display()))?;

    // 严格逐文件授权：仅允许原生文件选择器显式选定、已在原生归属表登记、或位于应用私有 `data_dir/imports` 内的文件；
    // 绝不将用户配置的公共下载/导出目录整体视作授权范围（修复 P1-07）。
    let imports_dir = state.data_dir.join("imports");

    let picked_ok = state
        .user_picked_paths
        .lock()
        .expect("user_picked_paths lock")
        .iter()
        .any(|p| p == &canon || same_authorized_file(p, &canon));
    let authorized = picked_ok
        || state.owned_media.contains_canonical_path(&canon)
        || cache_ops::is_direct_file_in_dir(&canon, &imports_dir);
    if !authorized {
        return Err("安全拦截：仅允许导入经原生文件选择器选定或已登记的本地视频文件".into());
    }

    let mut payload = build_imported_local_payload(&state, &canon).await?;
    // 外部原片标记为 `app_managed_copy = false`：移除媒体或清缓存永不删除用户原文件（修复 N01）
    let seq = state
        .owned_media
        .register_media(&payload.descriptor.media_id.0, &canon, false)?;
    payload.owned_media_seq = seq;
    Ok(payload)
}

#[tauri::command]
async fn import_local_video_bytes_cmd(
    file_name: String,
    bytes: Vec<u8>,
    state: State<'_, Arc<AppState>>,
) -> Result<ImportedLocalMediaPayload, String> {
    const MAX_IMPORT_BYTES: usize = 300 * 1024 * 1024;
    if bytes.is_empty() {
        return Err("导入的视频文件内容为空".into());
    }
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err("单次字节导入上限为 300 MB".into());
    }
    // 暂存写入独立目录 `imports_staging/`，与成品 `imports/` 物理隔离（修复 P1 #6）
    let staging_dir = state.data_dir.join("imports_staging");
    let imports_dir = state.data_dir.join("imports");
    let fname_for_stage = file_name.clone();
    let staged_path = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        use std::io::Write;
        let (dest, mut file) = create_exclusive_import_file(&staging_dir, &fname_for_stage)?;
        if let Err(e) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&dest);
            return Err(format!("保存导入视频失败: {e}"));
        }
        Ok(dest)
    })
    .await
    .map_err(|e| format!("写入导入视频任务异常: {e}"))??;

    // 原子发布至 `imports/` 并在双层 `file_lifecycle` 锁（进程内 Mutex → 跨进程 file_lifecycle.lock）内登记至 `owned_media`（修复 R7 P1 #3 / P1 #6）
    let (final_dest, media_id, seq) = {
        let _lifecycle = state
            .file_lifecycle_lock
            .lock()
            .expect("file_lifecycle_lock");
        let _os_lifecycle = acquire_file_lifecycle_lock(&state.data_dir)?;
        let _ = std::fs::create_dir_all(&imports_dir);
        let preferred = imports_dir.join(
            staged_path
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("imported.mp4")),
        );
        let published =
            core_ports::fs_persist::atomic_publish_disambiguated(&staged_path, &preferred)
                .map_err(|e| {
                    let _ = std::fs::remove_file(&staged_path);
                    format!("发布导入视频失败: {e}")
                })?;
        let key_hash = media_bucket_key(&published.to_string_lossy());
        let mid = format!("local:{}", &key_hash[..key_hash.len().min(16)]);
        match state.owned_media.register_media(&mid, &published, true) {
            Ok(seq) => (published, mid, seq),
            Err(e) => {
                let _ = std::fs::remove_file(&published);
                return Err(e);
            }
        }
    };

    match build_imported_local_payload(&state, &final_dest).await {
        Ok(mut payload) => {
            payload.owned_media_seq = seq;
            payload.managed_copy = state
                .owned_media
                .is_managed_copy(payload.descriptor.media_id.as_str());
            Ok(payload)
        }
        Err(e) => {
            let _ = state.owned_media.remove_by_media_ids(&[media_id]);
            Err(e)
        }
    }
}

#[tauri::command]
async fn begin_import_local_video_cmd(
    file_name: String,
    total_bytes: u64,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    const MAX_IMPORT_BYTES: u64 = 300 * 1024 * 1024;
    if total_bytes == 0 {
        return Err("导入的视频文件内容为空".into());
    }
    if total_bytes > MAX_IMPORT_BYTES {
        return Err("移动端单次流式导入上限为 300 MB".into());
    }
    gc_stale_staged_imports(&state, None);

    let current_epoch = state.ui_save_lock.lock().await.0;
    let seq = state
        .next_upload_seq
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let upload_id = format!("imp_{}_{}", std::process::id(), seq);

    // 在同一 `staged_imports` 互斥临界区内原子检查 8 会话上限并占位插入，彻底消除并发穿越上限的 TOCTOU（修复 P1 #6）
    let session_inner = Arc::new(Mutex::new(StagedImportInner {
        path: PathBuf::new(),
        file: None,
        written: 0,
        total_bytes,
        session_epoch: current_epoch,
        last_active_unix: unix_secs_now(),
        finalizing: false,
    }));
    {
        let mut map = state.staged_imports.lock().expect("staged_imports lock");
        if map.len() >= MAX_CONCURRENT_STAGED_IMPORTS {
            return Err("同时进行中的流式导入会话已达上限（8 个），请等待当前导入完成或取消后重试".into());
        }
        map.insert(
            upload_id.clone(),
            StagedImportSession {
                path: PathBuf::new(),
                inner: Arc::clone(&session_inner),
            },
        );
    }

    // RAII 守卫：若下方创建暂存文件失败，自动撤除已占用的会话槽位
    let mut slot_guard = StagedImportSlotGuard::new(&state, upload_id.clone(), None);
    let staging_dir = state.data_dir.join("imports_staging");
    let (staged_path, file) =
        tokio::task::spawn_blocking(move || create_exclusive_import_file(&staging_dir, &file_name))
            .await
            .map_err(|e| format!("初始化流式导入任务失败: {e}"))??;

    {
        let mut map = state.staged_imports.lock().expect("staged_imports lock");
        if let Some(entry) = map.get_mut(&upload_id) {
            entry.path = staged_path.clone();
            let mut inner = entry.inner.lock().expect("staged_import inner lock");
            inner.path = staged_path;
            inner.file = Some(file);
            inner.last_active_unix = unix_secs_now();
        } else {
            drop(file);
            let _ = std::fs::remove_file(&staged_path);
            return Err("流式导入会话已被中止".into());
        }
    }
    slot_guard.disarm();
    Ok(upload_id)
}

#[tauri::command]
async fn append_import_local_video_chunk_cmd(
    upload_id: String,
    chunk: Vec<u8>,
    state: State<'_, Arc<AppState>>,
) -> Result<u64, String> {
    const MAX_CHUNK_BYTES: usize = 4 * 1024 * 1024;
    if chunk.is_empty() {
        return Err("分块内容不能为空".into());
    }
    if chunk.len() > MAX_CHUNK_BYTES {
        return Err("单次导入分块超出 4 MiB 上限".into());
    }
    // 短暂查表取得单会话互斥锁后立即释放全表锁，保证两个并行导入互不阻塞（修复新 P2）
    let session_inner = {
        let guard = state.staged_imports.lock().expect("staged_imports lock");
        guard
            .get(&upload_id)
            .map(|e| Arc::clone(&e.inner))
            .ok_or_else(|| "流式导入会话不存在或已结束".to_string())?
    };

    tokio::task::spawn_blocking(move || -> Result<u64, String> {
        use std::io::Write;
        let mut sess = session_inner.lock().expect("staged_import inner lock");
        if sess.finalizing {
            return Err("该流式导入会话正在收尾完成，无法继续追加分块".into());
        }
        let next_written = sess
            .written
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| "导入字节计数溢出".to_string())?;
        if next_written > sess.total_bytes {
            return Err("分块累计长度超过声明的视频总大小".into());
        }
        let file = sess
            .file
            .as_mut()
            .ok_or_else(|| "导入文件句柄已关闭".to_string())?;
        file.write_all(&chunk)
            .map_err(|e| format!("写入视频分块失败: {e}"))?;
        sess.written = next_written;
        sess.last_active_unix = unix_secs_now();
        Ok(next_written)
    })
    .await
    .map_err(|e| format!("流式分块写入任务异常: {e}"))?
}

#[tauri::command]
async fn finish_import_local_video_cmd(
    upload_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<ImportedLocalMediaPayload, String> {
    // 关键交接与槽位清理不变量（修复 P1 #6 / P2-07）：
    // 1. 暂存文件始终位于独立 `imports_staging/`，清缓存扫描 `imports/` 绝不触碰；
    // 2. 全程挂载 `StagedImportSlotGuard`：无论校验、刷盘、发布还是 `register_media` 写盘哪一步 `?` 返回错误，
    //    必然自动释放 `staged_imports` 槽位并清理未发布临时文件，绝不占死 8 会话限额；
    // 3. 在与清缓存共享的 `file_lifecycle_lock` 内原子完成“发布到 `imports/` → 登记至 `owned_media` → 移出 `staged_imports`”，
    //    随后在成品已受永久保护状态下探测元数据与抽取封面。
    let session_inner = {
        let guard = state.staged_imports.lock().expect("staged_imports lock");
        guard
            .get(&upload_id)
            .map(|e| Arc::clone(&e.inner))
            .ok_or_else(|| "流式导入会话不存在或已结束".to_string())?
    };

    let (staged_path, file_to_sync, incomplete_msg) = {
        let mut sess = session_inner.lock().expect("staged_import inner lock");
        if sess.finalizing {
            return Err("该流式导入会话已在收尾处理中，请勿重复提交".into());
        }
        sess.finalizing = true;
        sess.last_active_unix = unix_secs_now();
        let file = sess.file.take();
        let err = if sess.written != sess.total_bytes {
            Some(format!(
                "导入视频分块不完整（已写入 {} / 预期 {} 字节）",
                sess.written, sess.total_bytes
            ))
        } else {
            None
        };
        (sess.path.clone(), file, err)
    };

    // 只要进入 finalizing，就挂载 RAII 清理守卫，确保任意错误路径均立即回收槽位与暂存文件
    let mut slot_guard =
        StagedImportSlotGuard::new(&state, upload_id.clone(), Some(staged_path.clone()));

    if let Some(msg) = incomplete_msg {
        drop(file_to_sync);
        return Err(msg);
    }

    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(f) = file_to_sync {
            f.sync_all()
                .map_err(|e| format!("刷盘导入视频失败: {e}"))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("完成流式导入任务异常: {e}"))??;

    let imports_dir = state.data_dir.join("imports");
    let (final_dest, media_id, seq) = {
        let _lifecycle = state
            .file_lifecycle_lock
            .lock()
            .expect("file_lifecycle_lock");
        let _os_lifecycle = acquire_file_lifecycle_lock(&state.data_dir)?;
        let _ = std::fs::create_dir_all(&imports_dir);
        let preferred = imports_dir.join(
            staged_path
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("imported.mp4")),
        );
        let published =
            core_ports::fs_persist::atomic_publish_disambiguated(&staged_path, &preferred)
                .map_err(|e| format!("发布导入视频失败: {e}"))?;
        // 暂存文件已发布到 `published`，更新守卫清理路径以便后续登记失败时回滚删掉 `published`
        slot_guard.set_cleanup_path(published.clone());

        let key_hash = media_bucket_key(&published.to_string_lossy());
        let mid = format!("local:{}", &key_hash[..key_hash.len().min(16)]);
        let seq = state.owned_media.register_media(&mid, &published, true)?;

        // 登记已持久化成功：在同把 `file_lifecycle_lock` 内移出 `staged_imports` 并解除守卫
        state
            .staged_imports
            .lock()
            .expect("staged_imports lock")
            .remove(&upload_id);
        slot_guard.disarm();
        (published, mid, seq)
    };

    match build_imported_local_payload(&state, &final_dest).await {
        Ok(mut payload) => {
            payload.owned_media_seq = seq;
            payload.managed_copy = state
                .owned_media
                .is_managed_copy(payload.descriptor.media_id.as_str());
            Ok(payload)
        }
        Err(e) => {
            let _ = state.owned_media.remove_by_media_ids(&[media_id]);
            Err(e)
        }
    }
}

#[tauri::command]
async fn abort_import_local_video_cmd(
    upload_id: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let removed = state
        .staged_imports
        .lock()
        .expect("staged_imports lock")
        .remove(&upload_id);
    if let Some(sess) = removed {
        if let Ok(mut inner) = sess.inner.lock() {
            inner.file.take();
        }
        let _ = tokio::fs::remove_file(&sess.path).await;
    }
    Ok(())
}

#[tauri::command]
fn get_disk_free_bytes_cmd(path: String) -> u64 {
    get_disk_free_bytes(&path)
}

#[tauri::command]
fn read_licenses_text() -> String {
    let candidates = [
        PathBuf::from("THIRD_PARTY_LICENSES.md"),
        std::env::current_exe()
            .ok()
            .and_then(|p| {
                p.parent()
                    .and_then(|d| d.parent())
                    .and_then(|d| d.parent())
                    .map(|r| r.join("THIRD_PARTY_LICENSES.md"))
            })
            .unwrap_or_default(),
    ];
    for p in candidates {
        if let Ok(txt) = std::fs::read_to_string(&p) {
            return txt;
        }
    }
    "TelePulse 核心与前端组件均严格选用 MIT / Apache-2.0 / BSD-3-Clause / ISC / Boost-1.0 宽松许可证；FFmpeg 仅通过独立外部 CLI 子进程调用，不静态或动态链接任何 GPL 库。".into()
}

/* ——— 代理、连接与 Telegram 登录 ——— */

#[tauri::command]
async fn detect_local_proxies_cmd() -> Vec<DetectedProxy> {
    detect_local_proxies().await
}

#[tauri::command]
async fn test_proxy_connection_cmd(proxy_url: Option<String>) -> ProxyTestResult {
    test_proxy_connection(proxy_url).await
}

#[tauri::command]
async fn set_download_dir_cmd(
    download_dir: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let trimmed = download_dir.trim().to_string();
    if trimmed.is_empty() || trimmed.contains(['\0', '\r', '\n']) {
        return Err("下载目录路径无效".into());
    }
    let state_arc = Arc::clone(&*state);
    let saved = trimmed.clone();
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&saved).map_err(|e| format!("无法创建下载目录: {e}"))?;
        let next_settings = {
            let guard = state_arc.settings.lock().expect("settings lock");
            let mut next = guard.clone();
            next.download_dir = saved.clone();
            next
        };
        save_settings(&state_arc.data_dir, &next_settings)?;
        {
            let mut guard = state_arc.settings.lock().expect("settings lock");
            guard.download_dir = saved.clone();
        }
        if let Err(e) = state_arc.runtime.update_saved_download_dir(&saved) {
            tracing::warn!("同步更新 credentials.json 下载目录失败: {e}");
        }
        Ok::<String, String>(saved)
    })
    .await
    .map_err(|e| format!("保存下载目录任务异常: {e}"))?
}

#[tauri::command]
async fn connect_telegram_cmd(
    req: ConnectRequest,
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let req_dl_dir = req.download_dir.trim().to_string();
    let cfg = SavedConnectionConfig {
        api_id: req.api_id,
        api_hash: req.api_hash,
        proxy_url: req.proxy_url,
        download_dir: if req_dl_dir.is_empty() {
            resolve_active_download_dir(&state)
        } else {
            req_dl_dir.clone()
        },
    };
    let snap = state.runtime.connect_telegram(cfg).await?;
    if !req_dl_dir.is_empty() {
        let mut next_settings = state.settings.lock().expect("settings lock").clone();
        next_settings.download_dir = req_dl_dir.clone();
        save_settings(&state.data_dir, &next_settings)?;
        let mut guard = state.settings.lock().expect("settings lock");
        guard.download_dir = req_dl_dir;
    }
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn export_or_poll_qr_login_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.export_or_poll_qr_login().await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn send_phone_code_cmd(
    phone: String,
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.send_phone_code(&phone).await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn verify_phone_code_cmd(
    code: String,
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.verify_phone_code(&code).await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn verify_2fa_password_cmd(
    password: String,
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.verify_2fa_password(&password).await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn logout_telegram_cmd(state: State<'_, Arc<AppState>>) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.logout().await;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
fn list_saved_telegram_accounts_cmd(
    state: State<'_, Arc<AppState>>,
) -> Vec<SavedTelegramAccount> {
    state.runtime.list_saved_accounts()
}

#[tauri::command]
async fn begin_add_telegram_account_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.begin_add_account().await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn switch_telegram_account_cmd(
    user_id: i64,
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.switch_account(user_id).await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

#[tauri::command]
async fn remove_saved_telegram_account_cmd(
    user_id: i64,
    state: State<'_, Arc<AppState>>,
) -> Result<AuthEventPayload, String> {
    let snap = state.runtime.remove_saved_account(user_id).await?;
    Ok(AuthEventPayload {
        state: snap.state,
        home_dc: snap.home_dc,
        saved_accounts: snap.saved_accounts,
        auth_epoch: snap.auth_epoch,
    })
}

/* ——— 链接解析、收藏夹同步、每日 2 次配额与内存池 ——— */

fn lookup_or_compute_video_key(state: &AppState, media_id: Option<&str>, raw_url: &str) -> String {
    if let Some(mid) = media_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(existing) = state
            .video_key_index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(mid)
            .cloned()
        {
            return existing;
        }
    }
    let clean_url = raw_url.trim().trim_end_matches('/');
    if !clean_url.is_empty() {
        if let Some(existing) = state
            .video_key_index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(clean_url)
            .cloned()
        {
            return existing;
        }
    }
    canonical_video_key(media_id, raw_url)
}

fn record_video_key_mapping(
    state: &AppState,
    media_id: &str,
    raw_url: &str,
    key: &str,
    bind_raw_url: bool,
) {
    let mut index = state
        .video_key_index
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mid = media_id.trim();
    if !mid.is_empty() {
        index.insert(mid.to_string(), key.to_string());
    }
    if bind_raw_url {
        let clean_url = raw_url.trim().trim_end_matches('/');
        if !clean_url.is_empty() {
            index.insert(clean_url.to_string(), key.to_string());
        }
    }
}

fn is_image_descriptor(desc: &MediaDescriptor) -> bool {
    desc.video.mime_type.starts_with("image/") || is_image_path(Path::new(&desc.video.file_name))
}

fn is_quota_exempt_image(
    state: &AppState,
    media_id: &str,
    file_name: &str,
    original_link: &str,
) -> bool {
    media_id.starts_with("tg:photo_")
        || media_id.starts_with("ext:img:")
        || media_id.starts_with("ext:tgweb_img:")
        || media_id.starts_with("ext:x:img")
        || is_image_path(Path::new(file_name))
        || multi_platform::detect_direct_image_ext(original_link).is_some()
        || state
            .runtime
            .items_now()
            .into_iter()
            .any(|d| d.media_id.0 == media_id && is_image_descriptor(&d))
}

fn url_is_strictly_video_only_platform(raw_url: &str) -> bool {
    if multi_platform::detect_direct_image_ext(raw_url).is_some() {
        return false;
    }
    let lower = raw_url.trim().to_ascii_lowercase();
    lower.contains("youtube.com/")
        || lower.contains("youtu.be/")
        || lower.contains("bilibili.com/video/")
        || lower.contains("b23.tv/")
        || lower.contains("vimeo.com/")
        || lower.contains("twitch.tv/")
        || lower.contains("ixigua.com/")
        || lower.contains("acfun.cn/")
}

fn filter_resolved_items_with_video_quota<F>(
    vault: &DailyQuotaVault,
    raw_url: &str,
    items: Vec<MediaDescriptor>,
    mut on_video_mapped: F,
) -> Result<Vec<MediaDescriptor>, String>
where
    F: FnMut(&str, &str, bool),
{
    if items.is_empty() {
        return Ok(items);
    }
    let single_item = items.len() == 1;
    let mut kept = Vec::with_capacity(items.len());
    let mut alias_keys = Vec::new();
    let mut first_err: Option<String> = None;
    for desc in items {
        if is_image_descriptor(&desc) {
            kept.push(desc);
            continue;
        }
        let link_ref = if desc.original_link.trim().is_empty() {
            raw_url
        } else {
            desc.original_link.as_str()
        };
        let key = canonical_video_key(Some(&desc.media_id.0), link_ref);
        match vault.check_can_consume_video(&key) {
            Ok(true) => {
                on_video_mapped(&desc.media_id.0, &key, single_item);
                alias_keys.push(key);
                kept.push(desc);
            }
            Ok(false) => {
                if let Err(err) = vault.record_video_consumption(&key) {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                    continue;
                }
                on_video_mapped(&desc.media_id.0, &key, single_item);
                alias_keys.push(key);
                kept.push(desc);
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if kept.is_empty() {
        if let Some(err) = first_err {
            return Err(err);
        }
    }
    if !alias_keys.is_empty() {
        vault.record_url_aliases(raw_url, &alias_keys);
    }
    Ok(kept)
}

fn consume_and_emit_video_quota(
    app: &AppHandle,
    state: &AppState,
    video_key: &str,
) -> Result<DailyQuotaSnapshot, String> {
    let snap = state.daily_quota.record_video_consumption(video_key)?;
    let _ = app.emit("telepulse://quota-updated", &snap);
    Ok(snap)
}

fn apply_oss_quota_to_resolved_items(
    app: &AppHandle,
    state: &AppState,
    raw_url: &str,
    items: Vec<MediaDescriptor>,
) -> Result<Vec<MediaDescriptor>, String> {
    let res = filter_resolved_items_with_video_quota(&state.daily_quota, raw_url, items, |mid, k, single| {
        record_video_key_mapping(state, mid, raw_url, k, single);
    });
    let _ = app.emit("telepulse://quota-updated", state.daily_quota.snapshot());
    res
}

#[tauri::command]
async fn resolve_link_cmd(
    raw_url: String,
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<MediaDescriptor>, String> {
    let mut settings = state.settings.lock().expect("settings lock").clone();
    settings.web_video_quality = clamp_oss_quality(&settings.web_video_quality).to_string();
    let effective_proxy = resolve_effective_proxy(&state).await;

    let is_tg = multi_platform::is_telegram_input(&raw_url);
    let parsed_tg = if is_tg {
        Some(TelegramLink::parse(raw_url.trim()))
    } else {
        None
    };
    let is_saved_messages = matches!(&parsed_tg, Some(Ok(TelegramLink::SavedMessages { .. })));

    if !is_saved_messages && url_is_strictly_video_only_platform(raw_url.trim()) {
        let pre_key = lookup_or_compute_video_key(&state, None, raw_url.trim());
        state
            .daily_quota
            .check_url_or_aliases_allowed(raw_url.trim(), &pre_key)?;
    }

    if is_tg {
        let parsed = parsed_tg.unwrap();
        let is_authorized = matches!(state.runtime.auth_state_now(), AuthState::Authorized { .. });
        let tg_started = std::time::Instant::now();
        let tg_proxy_desc = effective_proxy
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "direct".into());
        if is_authorized {
            match state
                .runtime
                .resolve_telegram_link(&raw_url, default_form_factor())
                .await
            {
                Ok(items) => {
                    let clean: Vec<_> = items.into_iter().filter(|d| !is_builtin_demo(d)).collect();
                    diag_log::append_diag_log(
                        &state.data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "resolve".into(),
                            engine: "mtproto".into(),
                            platform: "Telegram".into(),
                            url: raw_url.clone(),
                            ok: true,
                            elapsed_ms: tg_started.elapsed().as_millis() as u64,
                            proxy_used: tg_proxy_desc,
                            summary: format!("MTProto 解析成功（{} 个视频）", clean.len()),
                            detail: String::new(),
                        },
                    );
                    let allowed = if is_saved_messages {
                        clean
                    } else {
                        apply_oss_quota_to_resolved_items(&app, &state, &raw_url, clean)?
                    };
                    spawn_thumbnail_fetches(app, Arc::clone(&*state), &allowed);
                    return Ok(allowed);
                }
                Err(err) => {
                    let msg = format_port_error(err);
                    diag_log::append_diag_log(
                        &state.data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "resolve".into(),
                            engine: "mtproto".into(),
                            platform: "Telegram".into(),
                            url: raw_url,
                            ok: false,
                            elapsed_ms: tg_started.elapsed().as_millis() as u64,
                            proxy_used: tg_proxy_desc,
                            summary: msg.clone(),
                            detail: String::new(),
                        },
                    );
                    return Err(msg);
                }
            }
        }

        // 未登录免配置态：公开频道/消息直连网页通道解析，评论区/私密群/收藏夹直接提示连接账号
        match parsed {
            Ok(TelegramLink::PublicPost {
                comment_id: Some(cid),
                ..
            }) => {
                return Err(format!(
                    "AUTH_REQUIRED::频道评论区视频 (?comment={cid}) 存储于关联讨论群组，网页免登录通道无法读取评论楼；请先连接 Telegram 账号以直接解析原片"
                ));
            }
            Ok(TelegramLink::PublicPost { .. }) => {
                if let Ok(items) = multi_platform::resolve_external_url(
                    &raw_url,
                    &state.data_dir,
                    &settings,
                    effective_proxy.as_deref(),
                )
                .await
                {
                    if !items.is_empty() {
                        state.ext_downloads.cache_resolved_thumbs(&items);
                        let descs: Vec<MediaDescriptor> =
                            items.into_iter().map(|r| r.descriptor).collect();
                        let allowed =
                            apply_oss_quota_to_resolved_items(&app, &state, &raw_url, descs)?;
                        spawn_thumbnail_fetches(app, Arc::clone(&*state), &allowed);
                        return Ok(allowed);
                    }
                }
                if let Ok(img_items) = multi_platform::resolve_telegram_public_web_images(
                    &raw_url,
                    effective_proxy.as_deref(),
                )
                .await
                {
                    if !img_items.is_empty() {
                        state.ext_downloads.cache_resolved_thumbs(&img_items);
                        let descs: Vec<MediaDescriptor> =
                            img_items.into_iter().map(|r| r.descriptor).collect();
                        let allowed =
                            apply_oss_quota_to_resolved_items(&app, &state, &raw_url, descs)?;
                        spawn_thumbnail_fetches(app, Arc::clone(&*state), &allowed);
                        return Ok(allowed);
                    }
                }
                return Err("AUTH_REQUIRED::该公开频道媒体可能较大或受网页预览限制；连接 Telegram 账号即可免填 API 下载原片".into());
            }
            Ok(TelegramLink::PrivatePost { .. }) | Ok(TelegramLink::SavedMessages { .. }) => {
                return Err("AUTH_REQUIRED::私密群组 (t.me/c/...) 与个人收藏夹需要验证群成员身份；请先连接 Telegram 账号".into());
            }
            Err(e) => {
                return Err(format_port_error(PortError::InvalidLink(e)));
            }
        }
    }

    let items = multi_platform::resolve_external_url(
        &raw_url,
        &state.data_dir,
        &settings,
        effective_proxy.as_deref(),
    )
    .await?;
    state.ext_downloads.cache_resolved_thumbs(&items);
    let descs: Vec<MediaDescriptor> = items.into_iter().map(|r| r.descriptor).collect();
    let allowed = apply_oss_quota_to_resolved_items(&app, &state, &raw_url, descs)?;
    spawn_thumbnail_fetches(app, Arc::clone(&*state), &allowed);
    Ok(allowed)
}

#[tauri::command]
async fn list_joined_chats_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<JoinedChatSummary>, String> {
    state
        .runtime
        .list_joined_chats(220)
        .await
        .map_err(format_port_error)
}

#[tauri::command]
async fn scan_chat_videos_cmd(
    chat_id: i64,
    limit: usize,
    min_size_mb: u64,
    keyword: String,
    media_kind: Option<String>,
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<MediaDescriptor>, String> {
    let items = state
        .runtime
        .scan_chat_media(
            chat_id,
            limit,
            min_size_mb.saturating_mul(1024 * 1024),
            &keyword,
            media_kind.as_deref(),
        )
        .await
        .map_err(format_port_error)?;
    spawn_thumbnail_fetches(app, Arc::clone(&*state), &items);
    Ok(items)
}

#[tauri::command]
async fn sync_saved_messages_cmd(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<MediaDescriptor>, String> {
    let items = state
        .runtime
        .resolve_telegram_link("tg://saved", default_form_factor())
        .await
        .map_err(format_port_error)?;
    let clean: Vec<_> = items.into_iter().filter(|d| !is_builtin_demo(d)).collect();
    spawn_thumbnail_fetches(app, Arc::clone(&*state), &clean);
    Ok(clean)
}

fn build_cache_protection_set(state: &AppState, download_dir: &str) -> CacheProtectionSet {
    let (referenced_local_paths, owned_ok) =
        match state.owned_media.collect_active_normalized_paths_from_disk() {
            Ok(set) => (set, true),
            Err(e) => {
                tracing::error!("读取 owned_media.json 失败，已阻止破坏性缓存清理: {e}");
                (HashSet::new(), false)
            }
        };
    let mut prot = CacheProtectionSet {
        referenced_local_paths,
        active_or_paused_media_ids: HashSet::new(),
        active_or_paused_file_names: HashSet::new(),
        protection_incomplete: !owned_ok,
    };

    // 保护正在分块流式上传及正在后台下载中的实时运行对象（即使前端 400ms 防抖尚未落盘 ui_state）
    if let Ok(staged) = state.staged_imports.lock() {
        for sess in staged.values() {
            prot.referenced_local_paths
                .insert(normalize_path_key(&sess.path));
        }
    }
    if let Ok(active_runs) = state.active_download_runs.lock() {
        for mid in active_runs.keys() {
            prot.active_or_paused_media_ids.insert(mid.clone());
        }
    }

    let settings = state.settings.lock().expect("settings lock").clone();
    match try_load_ui_state(&state.data_dir, download_dir) {
        Ok(ui) => {
            let by_id: HashMap<String, &MediaDescriptor> = ui
                .media_items
                .iter()
                .chain(
                    ui.tg_account_archives
                        .values()
                        .flat_map(|a| a.media_items.iter()),
                )
                .map(|m| (m.media_id.0.clone(), m))
                .collect();
            let all_tasks = ui
                .tasks
                .iter()
                .chain(ui.tg_account_archives.values().flat_map(|a| a.tasks.iter()));
            for t in all_tasks {
                if let Some(ref lp) = t.local_path {
                    prot.referenced_local_paths
                        .insert(normalize_path_key(Path::new(lp)));
                }
                if t.status != "done" {
                    prot.active_or_paused_media_ids.insert(t.media_id.clone());
                    if let Some(m) = by_id.get(&t.media_id) {
                        prot.active_or_paused_file_names
                            .insert(m.video.file_name.to_ascii_lowercase());
                        let (_, target_fname) = build_target_dir_and_filename(
                            download_dir,
                            &m.source_label,
                            m.message_id,
                            &m.title,
                            &m.video.file_name,
                            &settings,
                        );
                        prot.active_or_paused_file_names
                            .insert(target_fname.to_ascii_lowercase());
                        if m.message_id > 0 {
                            prot.active_or_paused_file_names.insert(
                                disambiguated_file_name(&target_fname, m.message_id)
                                    .to_ascii_lowercase(),
                            );
                        }
                    }
                }
            }
        }
        Err(e) => {
            tracing::error!("读取 ui_state.json 失败，已标记保护集不完整以阻止破坏性清理: {e}");
            prot.protection_incomplete = true;
        }
    }
    prot
}

#[tauri::command]
async fn get_cache_stats_cmd(state: State<'_, Arc<AppState>>) -> Result<CacheStatsPayload, String> {
    let dl_dir = resolve_active_download_dir(&state);
    let state_arc = Arc::clone(&*state);
    tokio::task::spawn_blocking(move || {
        let prot = build_cache_protection_set(&state_arc, &dl_dir);
        scan_cache_stats(
            state_arc.media_server.thumb_root(),
            &state_arc.data_dir,
            Path::new(&dl_dir),
            &prot,
        )
    })
    .await
    .map_err(|e| format!("扫描缓存目录失败: {e}"))
}

#[tauri::command]
async fn clear_app_cache_cmd(
    include_incomplete_parts: bool,
    state: State<'_, Arc<AppState>>,
) -> Result<CacheClearResult, String> {
    let dl_dir = resolve_active_download_dir(&state);
    let state_arc = Arc::clone(&*state);
    tokio::task::spawn_blocking(move || {
        // 全局锁序：state.file_lifecycle_lock → OS file_lifecycle.lock → owned_media.inner → owned_media.lock（修复 R7 P1 #3 & Arch #2）
        let _lifecycle = state_arc
            .file_lifecycle_lock
            .lock()
            .expect("file_lifecycle_lock");
        let _os_lifecycle = acquire_file_lifecycle_lock(&state_arc.data_dir)?;

        gc_stale_staged_imports(&state_arc, None);
        let active_staged = active_staged_import_keys(&state_arc);
        let staged_removed =
            cleanup_orphaned_staging_files(&state_arc.data_dir, 1800, &active_staged);

        let prot = build_cache_protection_set(&state_arc, &dl_dir);
        let prot_for_claim = prot.clone();
        let state_live = Arc::clone(&state_arc);
        let mut res = clear_app_cache_with_atomic_claim(
            state_arc.media_server.thumb_root(),
            &state_arc.data_dir,
            Path::new(&dl_dir),
            include_incomplete_parts,
            &prot,
            move |p| try_claim_in_locked_cache_clear(&state_live, &prot_for_claim, p),
        )?;
        res.removed_files = res.removed_files.saturating_add(staged_removed);
        state_arc.media_server.unregister_missing_files();
        Ok(res)
    })
    .await
    .map_err(|e| format!("清理缓存失败: {e}"))?
}

#[tauri::command]
async fn remove_media_cache_cmd(
    media_ids: Vec<String>,
    delete_managed_copies: Option<bool>,
    forget_missing_managed: Option<bool>,
    state: State<'_, Arc<AppState>>,
) -> Result<state::RemoveMediaCacheOutcome, String> {
    let allow_managed = delete_managed_copies.unwrap_or(false);
    let state_arc = Arc::clone(&*state);
    tokio::task::spawn_blocking(move || -> Result<state::RemoveMediaCacheOutcome, String> {
        let _lifecycle = state_arc
            .file_lifecycle_lock
            .lock()
            .expect("file_lifecycle_lock");
        let _os_lifecycle = acquire_file_lifecycle_lock(&state_arc.data_dir)?;

        // 默认不删除受管副本，仅显式永久删除才尝试 remove_file，失败项保留登记供重试。
        let forget_missing = forget_missing_managed.unwrap_or(false);
        let mut outcome = state_arc.owned_media.remove_by_media_ids_detailed(
            &media_ids,
            allow_managed,
            forget_missing,
        )?;
        if forget_missing {
            return Ok(outcome);
        }
        let thumb_root = state_arc.media_server.thumb_root();
        let failed_set: HashSet<&str> = outcome
            .failed_media_ids
            .iter()
            .map(|s| s.as_str())
            .collect();
        for id in &media_ids {
            if failed_set.contains(id.as_str()) {
                continue;
            }
            if !allow_managed && state_arc.owned_media.is_managed_copy(id) {
                continue;
            }
            let bucket = media_bucket_key(id);
            let dir = thumb_root.join(bucket);
            if dir.is_dir() && std::fs::remove_dir_all(&dir).is_ok() {
                outcome.removed_count += 1;
            }
        }
        state_arc.media_server.unregister_missing_files();
        Ok(outcome)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_to_public_media_cmd(path: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || export_file_to_public_media(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn trim_memory_cmd(
    level: MemoryPressureLevel,
    state: State<'_, Arc<AppState>>,
) -> MemoryTelemetry {
    state.runtime.trim_memory(level)
}

/* ——— 多任务下载队列、独立 TCP 连接池与断点续传 ——— */

fn register_download_run(state: &AppState, media_id: &str) -> u64 {
    let run_id = state
        .next_download_run_id
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    state
        .active_download_runs
        .lock()
        .expect("active_download_runs lock")
        .insert(media_id.to_string(), run_id);
    run_id
}

fn is_download_run_current(state: &AppState, media_id: &str, run_id: u64) -> bool {
    state
        .active_download_runs
        .lock()
        .expect("active_download_runs lock")
        .get(media_id)
        == Some(&run_id)
}

/// 严格分层匹配 Telegram 恢复/引用刷新候选视频（修复 P1 #5）：
/// 1. 优先精确匹配稳定 `media_id`；
/// 2. 次选校验唯一定位的 `(chat_id?, message_id)`（若存在多条同消息媒体则拒绝猜选）；
/// 3. **严禁仅凭 `file_name` 匹配**，防止收藏夹或频道中两个同名视频时错把另一段视频登记到原任务下。
fn match_telegram_resume_candidate(
    resolved: Vec<MediaDescriptor>,
    expected_media_id: &str,
    msg_id_hint: i64,
) -> Result<MediaDescriptor, String> {
    if let Some(exact) = resolved.iter().find(|d| d.media_id.0 == expected_media_id) {
        return Ok(exact.clone());
    }
    let mut has_expected_doc_id = false;
    let expected_chat_id = expected_media_id.strip_prefix("tg:live_").and_then(|rest| {
        let mut parts = rest.split('_');
        let chat = parts.next()?.parse::<i64>().ok();
        let _msg = parts.next()?;
        if parts.next().is_some_and(|doc| !doc.is_empty()) {
            has_expected_doc_id = true;
        }
        chat
    });
    if has_expected_doc_id {
        return Err("原消息视频附件已变更或被替换，已拒绝将旧任务映射至新视频（请重新解析）".into());
    }

    if msg_id_hint > 0 {
        let msg_matches: Vec<MediaDescriptor> = resolved
            .into_iter()
            .filter(|d| {
                d.message_id == msg_id_hint
                    && expected_chat_id.map(|cid| d.chat_id == cid).unwrap_or(true)
            })
            .collect();
        if msg_matches.len() == 1 {
            return Ok(msg_matches.into_iter().next().expect("single match"));
        }
        if msg_matches.len() > 1 {
            return Err("检测到多条同消息媒体，无法唯一确认目标视频，请重新选择任务".into());
        }
    }
    Err("原消息中未找到精确匹配的目标视频（可能已被删除或变更），请重新解析选择".into())
}

fn finish_tg_pre_cancel_if_current(state: &AppState, media_id: &str, run_id: u64) {
    if let Ok(mut g) = state.tg_pre_download_cancels.lock() {
        if matches!(g.get(media_id), Some((rid, _)) if *rid == run_id) {
            g.remove(media_id);
        }
    }
}

fn cancel_tg_pre_download(state: &AppState, media_id: &str) {
    if let Ok(mut g) = state.tg_pre_download_cancels.lock() {
        if let Some((_, tok)) = g.remove(media_id) {
            tok.cancel();
        }
    }
}

fn record_active_tg_target(state: &AppState, media_id: &str, run_id: u64, target_id: &str) {
    let runs = state
        .active_download_runs
        .lock()
        .expect("active_download_runs lock");
    if runs.get(media_id) != Some(&run_id) {
        return;
    }
    if let Ok(mut tg) = state.active_tg_target_ids.lock() {
        tg.insert(media_id.to_string(), (run_id, target_id.to_string()));
    }
}

fn clear_active_tg_target_if_current(state: &AppState, media_id: &str, run_id: u64) {
    if let Ok(mut tg) = state.active_tg_target_ids.lock() {
        if matches!(tg.get(media_id), Some((rid, _)) if *rid == run_id) {
            tg.remove(media_id);
        }
    }
}

fn lookup_active_tg_target(state: &AppState, media_id: &str) -> Option<String> {
    let cur_run = state
        .active_download_runs
        .lock()
        .ok()
        .and_then(|g| g.get(media_id).copied());
    state
        .active_tg_target_ids
        .lock()
        .ok()
        .and_then(|g| {
            g.get(media_id)
                .filter(|(rid, _)| cur_run.is_none_or(|c| c == *rid))
                .map(|(_, tid)| tid.clone())
        })
}

fn finish_download_run_if_current(state: &AppState, media_id: &str, run_id: u64) -> bool {
    finish_tg_pre_cancel_if_current(state, media_id, run_id);
    let mut guard = state
        .active_download_runs
        .lock()
        .expect("active_download_runs lock");
    if guard.get(media_id) == Some(&run_id) {
        guard.remove(media_id);
        drop(guard);
        clear_active_tg_target_if_current(state, media_id, run_id);
        true
    } else {
        false
    }
}

fn resume_manifest_matches_media_id(resume_path: &Path, expected_media_id: &str) -> bool {
    let Ok(txt) = std::fs::read_to_string(resume_path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt) else {
        return false;
    };
    val.get("media_id")
        .and_then(|v| v.as_str())
        .is_some_and(|mid| mid == expected_media_id)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn start_download_cmd(
    media_id: String,
    original_link: String,
    is_saved: bool,
    file_name: String,
    source_label: Option<String>,
    title: Option<String>,
    quality_override: Option<String>,
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let state_arc = Arc::clone(&*state);
    let src_label = source_label.unwrap_or_default();
    let item_title = title.unwrap_or_default();
    if !media_id.starts_with("local:")
        && !is_quota_exempt_image(&state_arc, &media_id, &file_name, &original_link)
    {
        let vkey = lookup_or_compute_video_key(&state_arc, Some(&media_id), &original_link);
        consume_and_emit_video_quota(&app, &state_arc, &vkey)?;
    }
    if is_external_media_id(&media_id) {
        let settings_snapshot = state.settings.lock().expect("settings lock").clone();
        let effective_q = quality_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings_snapshot.web_video_quality);
        let effective_quality_override = Some(clamp_oss_quality(effective_q).to_string());

        let run_id = register_download_run(&state_arc, &media_id);
        // 在 spawn 异步任务前同步预登记取消令牌与代次，消除立即取消丢失的竞态窗口（修复 P1-09）
        let pre_reg = state_arc.ext_downloads.pre_register_run(&media_id);
        tokio::spawn(async move {
            let settings = state_arc.settings.lock().expect("settings lock").clone();
            let base_dir = resolve_active_download_dir(&state_arc);
            let effective_proxy = resolve_effective_proxy(&state_arc).await;
            let msg_id_hint = extract_tg_msg_id(&media_id).unwrap_or(0);
            let (target_dir, target_file_name) = build_target_dir_and_filename(
                &base_dir,
                &src_label,
                msg_id_hint,
                &item_title,
                &file_name,
                &settings,
            );

            let app_prog = app.clone();
            let res = state_arc
                .ext_downloads
                .download_external_video(
                    &media_id,
                    &original_link,
                    &target_dir,
                    &target_file_name,
                    &state_arc.data_dir,
                    &settings,
                    effective_quality_override.as_deref(),
                    effective_proxy.as_deref(),
                    Some(pre_reg),
                    move |prog| {
                        let _ = app_prog.emit("telepulse://progress-batch", vec![prog]);
                    },
                )
                .await;

            if !is_download_run_current(&state_arc, &media_id, run_id) {
                return;
            }

            match res {
                Ok(path) => {
                    let owned_media_seq = state_arc
                        .owned_media
                        .register_media(&media_id, &path, false)
                        .unwrap_or_else(|_| state_arc.owned_media.current_seq());
                    let size_bytes = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let thumb_url = if is_image_path(&path) {
                        Some(format!(
                            "{}?v={stamp}",
                            state_arc.media_server.register_video(path.clone())
                        ))
                    } else {
                        let bucket = media_bucket_key(&media_id);
                        let cache_dir = state_arc.media_server.thumb_root().join(&bucket);
                        match local_media::extract_cover_frame(&path, &cache_dir).await {
                            Ok(cover_file) => Some(format!(
                                "{}?v={stamp}",
                                state_arc.media_server.thumb_url(&bucket, &cover_file)
                            )),
                            Err(_) => None,
                        }
                    };
                    // 封面抽取完成后、发出终态事件前再次原子核验 run_id，杜绝迟到终态覆盖新运行（修复 P1-09）
                    if !finish_download_run_if_current(&state_arc, &media_id, run_id) {
                        return;
                    }
                    let _ = app.emit(
                        "telepulse://download-finished",
                        DownloadFinishedPayload {
                            media_id,
                            path: path.to_string_lossy().to_string(),
                            size_bytes,
                            thumb_url,
                            owned_media_seq,
                        },
                    );
                }
                Err(msg) => {
                    if !finish_download_run_if_current(&state_arc, &media_id, run_id) {
                        return;
                    }
                    let paused_or_cancelled =
                        msg.contains("任务已暂停") || msg.contains("已取消排队");
                    let _ = app.emit(
                        "telepulse://download-failed",
                        DownloadFailedPayload {
                            media_id,
                            paused_or_cancelled,
                            error: msg,
                        },
                    );
                }
            }
        });
        return Ok(());
    }

    // 在 spawn Telegram 恢复/下载任务前同步登记共享取消令牌，覆盖重启恢复解析与引用刷新全链路（修复 P1 #5 / P1-09）
    let run_id = register_download_run(&state_arc, &media_id);
    let pre_cancel = CancellationToken::new();
    {
        let mut g = state_arc
            .tg_pre_download_cancels
            .lock()
            .expect("tg_pre_download_cancels lock");
        if let Some((_, old_tok)) = g.insert(media_id.clone(), (run_id, pre_cancel.clone())) {
            old_tok.cancel();
        }
    }

    tokio::spawn(async move {
        let tg_dl_started = std::time::Instant::now();
        let mut target_id = MediaId(media_id.clone());
        let msg_id_hint = extract_tg_msg_id(&media_id).unwrap_or(0);
        let resolve_input = if is_saved || original_link.trim().is_empty() {
            "tg://saved".to_string()
        } else {
            original_link.clone()
        };

        // 若是重启后从本地记录恢复的任务或 LRU 缓存已淘汰，自动重新解析一次并受 `pre_cancel` 约束（修复 P1 #5 & P1-1）。
        let has_in_catalog = state_arc.runtime.has_live_media(&target_id);

        if !has_in_catalog {
            let resolved_res = tokio::select! {
                biased;
                _ = pre_cancel.cancelled() => {
                    if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                        let _ = app.emit(
                            "telepulse://download-failed",
                            DownloadFailedPayload {
                                media_id,
                                paused_or_cancelled: true,
                                error: "任务已暂停或取消".into(),
                            },
                        );
                    }
                    return;
                }
                res = state_arc.runtime.resolve_telegram_link(&resolve_input, default_form_factor()) => res,
            };
            match resolved_res {
                Ok(resolved) => match match_telegram_resume_candidate(resolved, &media_id, msg_id_hint) {
                    Ok(matched) => {
                        target_id = matched.media_id;
                        record_active_tg_target(&state_arc, &media_id, run_id, &target_id.0);
                    }
                    Err(match_err) => {
                        if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                            let _ = app.emit(
                                "telepulse://download-failed",
                                DownloadFailedPayload {
                                    media_id,
                                    paused_or_cancelled: false,
                                    error: match_err,
                                },
                            );
                        }
                        return;
                    }
                },
                Err(err) => {
                    if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                        let _ = app.emit(
                            "telepulse://download-failed",
                            DownloadFailedPayload {
                                media_id,
                                paused_or_cancelled: false,
                                error: format_port_error(err),
                            },
                        );
                    }
                    return;
                }
            }
        }

        if pre_cancel.is_cancelled() || !is_download_run_current(&state_arc, &media_id, run_id) {
            if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                let _ = app.emit(
                    "telepulse://download-failed",
                    DownloadFailedPayload {
                        media_id,
                        paused_or_cancelled: true,
                        error: "任务已暂停或取消".into(),
                    },
                );
            }
            return;
        }

        let settings = state_arc.settings.lock().expect("settings lock").clone();
        let base_dir = resolve_active_download_dir(&state_arc);
        let (target_dir, target_fname) = build_target_dir_and_filename(
            &base_dir,
            &src_label,
            msg_id_hint,
            &item_title,
            &file_name,
            &settings,
        );
        let (custom_dir, custom_fname) =
            (Some(PathBuf::from(target_dir)), Some(target_fname));

        for attempt in 0..3 {
            if pre_cancel.is_cancelled() || !is_download_run_current(&state_arc, &media_id, run_id) {
                if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                    let _ = app.emit(
                        "telepulse://download-failed",
                        DownloadFailedPayload {
                            media_id,
                            paused_or_cancelled: true,
                            error: "任务已暂停或取消".into(),
                        },
                    );
                }
                return;
            }
            record_active_tg_target(&state_arc, &media_id, run_id, &target_id.0);
            match state_arc
                .runtime
                .download_video_to_disk_custom(
                    target_id.clone(),
                    custom_dir.clone(),
                    custom_fname.clone(),
                )
                .await
            {
                Ok(path) => {
                    if pre_cancel.is_cancelled()
                        || !is_download_run_current(&state_arc, &media_id, run_id)
                    {
                        return;
                    }
                    let owned_media_seq = state_arc
                        .owned_media
                        .register_media(&media_id, &path, false)
                        .unwrap_or_else(|_| state_arc.owned_media.current_seq());
                    let size_bytes = tokio::fs::metadata(&path).await.map(|m| m.len()).unwrap_or(0);
                    diag_log::append_diag_log(
                        &state_arc.data_dir,
                        DiagLogEntry {
                            id: 0,
                            timestamp_ms: 0,
                            action: "download".into(),
                            engine: "mtproto".into(),
                            platform: "Telegram".into(),
                            url: resolve_input.clone(),
                            ok: true,
                            elapsed_ms: tg_dl_started.elapsed().as_millis() as u64,
                            proxy_used: "mtproto".into(),
                            summary: format!("MTProto 下载完成 ({size_bytes} bytes)"),
                            detail: format!("path={}", path.display()),
                        },
                    );
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let thumb_url = if is_image_path(&path) {
                        Some(format!(
                            "{}?v={stamp}",
                            state_arc.media_server.register_video(path.clone())
                        ))
                    } else {
                        // 完成落盘后在后台顺便提取单帧清晰封面（-ss 关键帧快跳约 0.15s，不解码整部视频）
                        let bucket = media_bucket_key(&media_id);
                        let cache_dir = state_arc.media_server.thumb_root().join(&bucket);
                        match local_media::extract_cover_frame(&path, &cache_dir).await {
                            Ok(cover_file) => Some(format!(
                                "{}?v={stamp}",
                                state_arc.media_server.thumb_url(&bucket, &cover_file)
                            )),
                            Err(_) => None,
                        }
                    };
                    if !finish_download_run_if_current(&state_arc, &media_id, run_id) {
                        return;
                    }
                    let _ = app.emit(
                        "telepulse://download-finished",
                        DownloadFinishedPayload {
                            media_id,
                            path: path.to_string_lossy().to_string(),
                            size_bytes,
                            thumb_url,
                            owned_media_seq,
                        },
                    );
                    return;
                }
                Err(err) => {
                    let msg = format_port_error(err);
                    // Telegram 文件引用 (`file_reference`) 约 30~60 分钟失效：若排队等待过久或重试老任务命中该错，
                    // 在同一取消令牌下自动重拉原消息并严格匹配身份刷新 `live_docs` 后继续断点续传（修复 P1 #5）。
                    if is_file_reference_expired_msg(&msg) && attempt < 2 && !pre_cancel.is_cancelled() {
                        tracing::warn!(
                            media_id = %media_id,
                            attempt,
                            "Telegram 文件引用已过期，正在自动重新解析原消息刷新引用"
                        );
                        let refresh_res = tokio::select! {
                            biased;
                            _ = pre_cancel.cancelled() => {
                                if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                                    let _ = app.emit(
                                        "telepulse://download-failed",
                                        DownloadFailedPayload {
                                            media_id,
                                            paused_or_cancelled: true,
                                            error: "任务已暂停或取消".into(),
                                        },
                                    );
                                }
                                return;
                            }
                            res = state_arc.runtime.resolve_telegram_link(&resolve_input, default_form_factor()) => res,
                        };
                        match refresh_res {
                            Ok(resolved) => match match_telegram_resume_candidate(
                                resolved,
                                &media_id,
                                msg_id_hint,
                            ) {
                                Ok(matched) => {
                                    target_id = matched.media_id;
                                    record_active_tg_target(&state_arc, &media_id, run_id, &target_id.0);
                                    continue;
                                }
                                Err(match_err) => {
                                    if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                                        let _ = app.emit(
                                            "telepulse://download-failed",
                                            DownloadFailedPayload {
                                                media_id,
                                                paused_or_cancelled: false,
                                                error: format!("文件引用已过期：{match_err}"),
                                            },
                                        );
                                    }
                                    return;
                                }
                            },
                            Err(re_err) => {
                                if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                                    let _ = app.emit(
                                        "telepulse://download-failed",
                                        DownloadFailedPayload {
                                            media_id,
                                            paused_or_cancelled: false,
                                            error: format!(
                                                "文件引用已过期，自动刷新原消息失败: {}",
                                                format_port_error(re_err)
                                            ),
                                        },
                                    );
                                }
                                return;
                            }
                        }
                    }

                    if finish_download_run_if_current(&state_arc, &media_id, run_id) {
                        let paused_or_cancelled =
                            msg.contains("任务已暂停") || msg.contains("已取消排队");
                        if !paused_or_cancelled {
                            diag_log::append_diag_log(
                                &state_arc.data_dir,
                                DiagLogEntry {
                                    id: 0,
                                    timestamp_ms: 0,
                                    action: "download".into(),
                                    engine: "mtproto".into(),
                                    platform: "Telegram".into(),
                                    url: resolve_input.clone(),
                                    ok: false,
                                    elapsed_ms: tg_dl_started.elapsed().as_millis() as u64,
                                    proxy_used: "mtproto".into(),
                                    summary: msg.clone(),
                                    detail: format!("media_id={media_id}"),
                                },
                            );
                        }
                        let _ = app.emit(
                            "telepulse://download-failed",
                            DownloadFailedPayload {
                                media_id,
                                paused_or_cancelled,
                                error: msg,
                            },
                        );
                    }
                    return;
                }
            }
        }
    });
    Ok(())
}

#[tauri::command]
fn pause_download_cmd(media_id: String, state: State<'_, Arc<AppState>>) {
    cancel_tg_pre_download(&state, &media_id);
    if is_external_media_id(&media_id) {
        state.ext_downloads.pause(&media_id);
    } else {
        if let Some(tid) = lookup_active_tg_target(&state, &media_id) {
            if tid != media_id {
                state.runtime.pause_download(&MediaId(tid));
            }
        }
        state.runtime.pause_download(&MediaId(media_id));
    }
}

#[tauri::command]
fn cancel_download_cmd(
    media_id: String,
    file_name: Option<String>,
    source_label: Option<String>,
    title: Option<String>,
    state: State<'_, Arc<AppState>>,
) {
    cancel_tg_pre_download(&state, &media_id);
    let cur_run = state
        .active_download_runs
        .lock()
        .expect("active_download_runs lock")
        .remove(&media_id);
    let mapped_tg = state
        .active_tg_target_ids
        .lock()
        .ok()
        .and_then(|mut g| {
            g.remove(&media_id)
                .filter(|(rid, _)| cur_run.is_none_or(|c| c == *rid))
                .map(|(_, tid)| tid)
        });

    if is_external_media_id(&media_id) {
        state.ext_downloads.cancel(&media_id);
        return;
    }
    if let Some(tid) = mapped_tg {
        if tid != media_id {
            state.runtime.cancel_and_purge_media(&MediaId(tid));
        }
    }
    state.runtime.cancel_and_purge_media(&MediaId(media_id.clone()));

    // 仅当磁盘 `.resume.json` 明确绑定当前 `media_id` 时才做跨重启兜底清理，严禁盲按同名文件名误删其他任务分片
    if let Some(fname) = file_name {
        let base_dir = resolve_active_download_dir(&state);
        let settings = state.settings.lock().expect("settings lock").clone();
        let mid_hint = extract_tg_msg_id(&media_id).unwrap_or(0);
        let (target_dir, target_fname) = build_target_dir_and_filename(
            &base_dir,
            source_label.as_deref().unwrap_or(""),
            mid_hint,
            title.as_deref().unwrap_or(""),
            &fname,
            &settings,
        );
        let pairs = [(target_dir, target_fname), (base_dir, fname)];
        for (dir_s, cand_fname) in pairs {
            let dir = Path::new(&dir_s);
            let mut candidates = vec![cand_fname.clone()];
            if let Some(mid) = extract_tg_msg_id(&media_id) {
                candidates.push(disambiguated_file_name(&cand_fname, mid));
            }
            for cand in candidates {
                let p_res = dir.join(format!("{cand}.resume.json"));
                if resume_manifest_matches_media_id(&p_res, &media_id) {
                    let _ = std::fs::remove_file(dir.join(format!("{cand}.part")));
                    let _ = std::fs::remove_file(&p_res);
                }
            }
        }
    }
}

#[tauri::command]
fn set_download_concurrency_cmd(
    max_tasks: usize,
    workers_per_task: usize,
    state: State<'_, Arc<AppState>>,
) -> (usize, usize) {
    let mt = max_tasks.clamp(1, 5);
    let wk = workers_per_task.clamp(1, 16);
    state.runtime.set_download_concurrency(mt, wk);
    state.ext_downloads.set_concurrency(mt, wk);
    {
        let mut guard = state.settings.lock().expect("settings lock");
        guard.max_concurrent_tasks = mt;
        guard.workers_per_task = wk;
        let _ = save_settings(&state.data_dir, &guard);
    }
    state.runtime.download_concurrency()
}

#[tauri::command]
async fn get_resume_bitmap_cmd(
    file_name: String,
    download_dir: Option<String>,
    media_id: Option<String>,
    source_label: Option<String>,
    title: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<ResumeBitmapInfo>, String> {
    let base_dir = download_dir
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| resolve_active_download_dir(&state));
    let settings = state.settings.lock().expect("settings lock").clone();
    let mid_hint = media_id
        .as_deref()
        .and_then(extract_tg_msg_id)
        .unwrap_or(0);
    let (target_dir, target_fname) = build_target_dir_and_filename(
        &base_dir,
        source_label.as_deref().unwrap_or(""),
        mid_hint,
        title.as_deref().unwrap_or(""),
        &file_name,
        &settings,
    );
    tokio::task::spawn_blocking(move || {
        read_resume_bitmap(&target_dir, &target_fname, 192)
            .or_else(|| {
                if mid_hint > 0 {
                    read_resume_bitmap(&target_dir, &disambiguated_file_name(&target_fname, mid_hint), 192)
                } else {
                    None
                }
            })
            .or_else(|| read_resume_bitmap(&base_dir, &file_name, 192))
    })
    .await
    .map_err(|e| format!("读取断点位图任务异常: {e}"))
}

/* ——— 播放器、资源管理器与外部链接 ——— */

#[tauri::command]
fn detect_players_cmd() -> Vec<DetectedPlayer> {
    detect_players()
}

#[tauri::command]
fn launch_player_cmd(
    player_id: String,
    target: String,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let custom = state
        .settings
        .lock()
        .expect("settings lock")
        .custom_player_paths
        .get(&player_id)
        .cloned();
    launch_player(&player_id, custom.as_deref(), &target)
}

#[tauri::command]
fn reveal_in_explorer_cmd(path: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let trimmed = path.trim();
    if let Ok(canon) = std::fs::canonicalize(Path::new(trimmed)) {
        if canon.is_dir() {
            let dl_dir = resolve_active_download_dir(&state);
            for allowed in [dl_dir, state.default_download_dir.clone()] {
                if !allowed.trim().is_empty() {
                    if let Ok(ac) = std::fs::canonicalize(Path::new(&allowed)) {
                        if canon == ac {
                            return reveal_in_explorer(&canon.to_string_lossy());
                        }
                    }
                }
            }
        }
    }
    let canon = ensure_authorized_local_path(&state, &path)?;
    reveal_in_explorer(&canon.to_string_lossy())
}

#[tauri::command]
fn trash_local_file_cmd(
    path: String,
    output_path: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let canon = ensure_authorized_local_path(&state, &path)?;
    let canon_out = output_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| ensure_authorized_local_path(&state, s).map(|p| p.to_string_lossy().to_string()))
        .transpose()?;
    trash_local_file(&canon.to_string_lossy(), canon_out.as_deref())?;
    state.media_server.unregister_path(&canon);
    if let Some(ref out_s) = canon_out {
        state.media_server.unregister_path(Path::new(out_s));
    }
    Ok(())
}

#[tauri::command]
fn open_local_file_cmd(path: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let canon = ensure_authorized_local_path(&state, &path)?;
    if !canon.exists() {
        return Err(format!("本地文件不存在: {path}"));
    }
    if is_image_path(&canon) {
        return open_with_os_default(&canon.to_string_lossy());
    }
    let settings = state.settings.lock().expect("settings lock").clone();
    let custom = settings.custom_player_paths.get(&settings.player).cloned();
    launch_player(&settings.player, custom.as_deref(), &canon.to_string_lossy())
}

#[tauri::command]
async fn prepare_stream_playback_cmd(
    media_id: String,
    original_link: String,
    is_saved: bool,
    file_name: String,
    local_path: Option<String>,
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<StreamPlaybackPayload, String> {
    if let Some(trimmed) = local_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && Path::new(*s).exists())
    {
        let p = ensure_authorized_local_path(&state, trimmed)?;
        if p.is_file() {
            return Ok(StreamPlaybackPayload {
                stream_url: state.media_server.register_video(p),
                mode: "local".into(),
                local_ready: true,
            });
        }
    }

    if !media_id.starts_with("local:")
        && !is_quota_exempt_image(&state, &media_id, &file_name, &original_link)
    {
        let vkey = lookup_or_compute_video_key(&state, Some(&media_id), &original_link);
        consume_and_emit_video_quota(&app, &state, &vkey)?;
    }

    if is_external_media_id(&media_id) {
        if media_id.starts_with("ext:img:")
            || media_id.starts_with("ext:tgweb_img:")
            || media_id.starts_with("ext:x:img_")
            || multi_platform::detect_direct_image_ext(&original_link).is_some()
        {
            let effective_proxy = resolve_effective_proxy(&state).await;
            let ext = multi_platform::detect_direct_image_ext(&original_link).unwrap_or("jpg");
            let entry = local_media::RemoteProxyEntry {
                url: original_link.clone(),
                referer: original_link.clone(),
                user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".into(),
                proxy_url: effective_proxy,
                content_length: None,
                mime_type: multi_platform::image_mime_for_ext(ext).into(),
            };
            let url = state.media_server.register_remote_stream(&media_id, entry);
            return Ok(StreamPlaybackPayload {
                stream_url: url,
                mode: "proxy".into(),
                local_ready: false,
            });
        }
        if (media_id.starts_with("direct:") || media_id.starts_with("hls:"))
            && (is_mobile_os() || media_id.starts_with("hls:"))
            && original_link.starts_with("http")
        {
            return Ok(StreamPlaybackPayload {
                stream_url: original_link,
                mode: "direct".into(),
                local_ready: false,
            });
        }
        let settings = state.settings.lock().expect("settings lock").clone();
        let effective_proxy = resolve_effective_proxy(&state).await;
        let entry = multi_platform::extract_playable_stream(
            &original_link,
            &state.data_dir,
            &settings,
            effective_proxy.as_deref(),
        )
        .await?;
        let url = state.media_server.register_remote_stream(&media_id, entry);
        return Ok(StreamPlaybackPayload {
            stream_url: url,
            mode: "proxy".into(),
            local_ready: false,
        });
    }

    // Telegram MTProto 边下边播（内置环回 206 桥，优先零拷贝直读已落盘 .part 分片 + 后续分片预取）
    if let Some(found) = state.runtime.items_now().into_iter().find(|d| {
        d.media_id.0 == media_id && !is_builtin_demo(d) && state.runtime.has_live_media(&d.media_id)
    }) {
        if let Some(u) = found.loopback_stream_url {
            return Ok(StreamPlaybackPayload {
                stream_url: u,
                mode: "mtproto".into(),
                local_ready: false,
            });
        }
    }

    if !matches!(state.runtime.auth_state_now(), AuthState::Authorized { .. }) {
        return Err("AUTH_REQUIRED::该 Telegram 云端视频需先扫码登录一次才能开启 MTProto 边下边播".into());
    }

    let resolve_input = if is_saved || original_link.trim().is_empty() {
        "tg://saved".to_string()
    } else {
        original_link
    };
    let resolved = state
        .runtime
        .resolve_telegram_link(&resolve_input, default_form_factor())
        .await
        .map_err(format_port_error)?;
    let _ = file_name;
    let matched = match_telegram_resume_candidate(resolved, &media_id, 0)?
        .loopback_stream_url
        .ok_or_else(|| "无法获取该 Telegram 视频的边下边播流地址".to_string())?;

    Ok(StreamPlaybackPayload {
        stream_url: matched,
        mode: "mtproto".into(),
        local_ready: false,
    })
}

#[tauri::command]
fn open_external_url_cmd(url: String) -> Result<(), String> {
    open_external_url(&url)
}

/* ——— 封面抽取 ——— */

fn find_cached_cover(cache_dir: &Path) -> Option<&'static str> {
    for name in ["cover.jpg", "cover.webp", "cover.png"] {
        let p = cache_dir.join(name);
        if let Ok(meta) = std::fs::metadata(&p) {
            if meta.is_file() && meta.len() > 0 {
                return Some(name);
            }
        }
    }
    None
}

fn cover_filename_for_bytes(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "cover.png"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "cover.webp"
    } else {
        "cover.jpg"
    }
}

async fn fetch_and_cache_remote_thumbnail(
    state: &Arc<AppState>,
    media_id: &str,
) -> Option<String> {
    let bucket = media_bucket_key(media_id);
    let cache_dir = state.media_server.thumb_root().join(&bucket);
    if let Some(existing) = find_cached_cover(&cache_dir) {
        return Some(state.media_server.thumb_url(&bucket, existing));
    }

    let _permit = state.thumb_sem.acquire().await.ok()?;
    if let Some(existing) = find_cached_cover(&cache_dir) {
        return Some(state.media_server.thumb_url(&bucket, existing));
    }

    let bytes = if media_id.starts_with("ext:") {
        let proxy_policy = state
            .settings
            .lock()
            .expect("settings lock")
            .web_proxy_policy
            .clone();
        let saved_proxy = resolve_effective_proxy(state).await;
        state
            .ext_downloads
            .download_cached_thumbnail(media_id, &proxy_policy, saved_proxy.as_deref())
            .await?
    } else {
        state
            .runtime
            .fetch_media_thumbnail_bytes(&MediaId(media_id.to_string()))
            .await
            .ok()
            .flatten()?
    };
    if bytes.is_empty() {
        return None;
    }

    let fname = cover_filename_for_bytes(&bytes);
    tokio::fs::create_dir_all(&cache_dir).await.ok()?;
    tokio::fs::write(cache_dir.join(fname), &bytes).await.ok()?;
    Some(state.media_server.thumb_url(&bucket, fname))
}

fn spawn_thumbnail_fetches(app: AppHandle, state: Arc<AppState>, items: &[MediaDescriptor]) {
    for item in items {
        let media_id = item.media_id.0.clone();
        let state_bg = Arc::clone(&state);
        let app_bg = app.clone();
        tokio::spawn(async move {
            if let Some(thumb_url) = fetch_and_cache_remote_thumbnail(&state_bg, &media_id).await {
                let _ = app_bg.emit(
                    "telepulse://thumbnail-ready",
                    ThumbnailReadyPayload {
                        media_id,
                        thumb_url,
                    },
                );
            }
        });
    }
}

#[tauri::command]
async fn ensure_media_thumbnail_cmd(
    media_id: String,
    local_path: Option<String>,
    original_link: Option<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    let bucket = media_bucket_key(&media_id);
    let cache_dir = state.media_server.thumb_root().join(&bucket);
    if let Some(existing) = find_cached_cover(&cache_dir) {
        return Ok(Some(state.media_server.thumb_url(&bucket, existing)));
    }

    let state_arc = Arc::clone(&*state);
    if let Some(url) = fetch_and_cache_remote_thumbnail(&state_arc, &media_id).await {
        return Ok(Some(url));
    }

    if let Some(trimmed) = local_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && Path::new(*s).exists())
    {
        let path = ensure_authorized_local_path(&state, trimmed)?;
        if path.is_file() {
            if is_image_path(&path) {
                return Ok(Some(state.media_server.register_video(path)));
            }
            if let Ok(cover_file) = local_media::extract_cover_frame(&path, &cache_dir).await {
                return Ok(Some(state.media_server.thumb_url(&bucket, &cover_file)));
            }
        }
    }

    if let Some(link) = original_link.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        if media_id.starts_with("ext:") {
            let settings = state.settings.lock().expect("settings lock").clone();
            let saved_proxy = resolve_effective_proxy(&state).await;
            if let Ok(resolved) = multi_platform::resolve_external_url(
                &link,
                &state.data_dir,
                &settings,
                saved_proxy.as_deref(),
            )
            .await
            {
                state.ext_downloads.cache_resolved_thumbs(&resolved);
                if let Some(url) = fetch_and_cache_remote_thumbnail(&state_arc, &media_id).await {
                    return Ok(Some(url));
                }
            }
        } else if matches!(state.runtime.auth_state_now(), AuthState::Authorized { .. }) {
            let _ = state
                .runtime
                .resolve_telegram_link(&link, default_form_factor())
                .await;
            if let Some(url) = fetch_and_cache_remote_thumbnail(&state_arc, &media_id).await {
                return Ok(Some(url));
            }
        }
    }

    Ok(None)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let wake_app: Arc<Mutex<Option<AppHandle>>> = Arc::new(Mutex::new(None));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let _single_instance_guard = {
        let wake_app_cb = Arc::clone(&wake_app);
        let guard = system_ops::acquire_single_instance_or_wake(
            "Local\\TelePulse_Wake_Oss",
            move || {
                if let Ok(g) = wake_app_cb.lock() {
                    if let Some(ref app) = *g {
                        show_and_focus_main_window(app);
                    }
                }
            },
        );
        if guard.is_none() {
            return;
        }
        guard
    };

    tauri::Builder::default()
        .setup(move |app| {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let Ok(mut g) = wake_app.lock() {
                *g = Some(app.handle().clone());
            }
            let data_dir = if is_mobile_os() {
                app.path()
                    .app_data_dir()
                    .unwrap_or_else(|_| std::env::temp_dir().join("telepulse_data"))
            } else {
                let candidate = TelegramConfig::default().data_dir;
                if std::fs::create_dir_all(&candidate).is_ok() {
                    candidate
                } else {
                    app.path().app_data_dir().unwrap_or(candidate)
                }
            };
            let _ = std::fs::create_dir_all(&data_dir);

            let default_download_dir = if is_mobile_os() {
                app.path()
                    .download_dir()
                    .or_else(|_| app.path().app_local_data_dir())
                    .unwrap_or_else(|_| data_dir.clone())
                    .join("TelePulse")
                    .to_string_lossy()
                    .to_string()
            } else {
                SavedConnectionConfig::default_download_dir()
            };
            let _ = std::fs::create_dir_all(&default_download_dir);

            let mut settings = load_settings(&data_dir);
            settings.web_video_quality = clamp_oss_quality(&settings.web_video_quality).to_string();

            let tg_cfg = TelegramConfig {
                data_dir: data_dir.clone(),
                compliance_mode: ComplianceMode::Permissive,
            };
            let form_factor = default_form_factor();

            let (runtime, media_server) = tauri::async_runtime::block_on(async {
                let rt = TelePulseRuntime::bootstrap(form_factor, tg_cfg)
                    .await
                    .map_err(std::io::Error::other)?;
                let ms = LocalMediaServer::spawn(data_dir.join("thumbs"))
                    .await
                    .map_err(std::io::Error::other)?;
                Ok::<_, std::io::Error>((rt, ms))
            })?;

            runtime.set_download_concurrency(
                settings.max_concurrent_tasks.clamp(1, 5),
                settings.workers_per_task.clamp(1, 16),
            );
            let ext_downloads = ExternalDownloadManager::default();
            ext_downloads.set_concurrency(
                settings.max_concurrent_tasks.clamp(1, 5),
                settings.workers_per_task.clamp(1, 16),
            );

            // 启动后台领域事件到 Tauri WebView 事件通道的转发器
            let mut rx = runtime.subscribe_events();
            let app_handle = app.handle().clone();
            let runtime_evt = runtime.clone();
            tauri::async_runtime::spawn(async move {
                let mut pending_progress: HashMap<MediaId, TransferProgress> = HashMap::new();
                let mut last_phases: HashMap<MediaId, DownloadPhase> = HashMap::new();
                let mut flush_tick = tokio::time::interval(std::time::Duration::from_millis(250));
                flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                loop {
                    tokio::select! {
                        ev = rx.recv() => {
                            match ev {
                                Ok(EngineEvent::AuthStateChanged { state: _ }) => {
                                    let snap = runtime_evt.auth_snapshot();
                                    let _ = app_handle.emit(
                                        "telepulse://auth-changed",
                                        AuthEventPayload {
                                            state: snap.state,
                                            home_dc: snap.home_dc,
                                            saved_accounts: snap.saved_accounts,
                                            auth_epoch: snap.auth_epoch,
                                        },
                                    );
                                }
                                Ok(EngineEvent::MediaResolved { items }) => {
                                    let clean: Vec<_> =
                                        items.into_iter().filter(|d| !is_builtin_demo(d)).collect();
                                    if !clean.is_empty() {
                                        let _ = app_handle.emit("telepulse://media-resolved", clean);
                                    }
                                }
                                Ok(EngineEvent::ProgressBatch { updates }) => {
                                    let mut phase_changed = false;
                                    for u in updates {
                                        if last_phases.get(&u.media_id) != Some(&u.phase) {
                                            phase_changed = true;
                                            if matches!(u.phase, DownloadPhase::Completed) {
                                                last_phases.remove(&u.media_id);
                                            } else {
                                                last_phases.insert(u.media_id.clone(), u.phase);
                                            }
                                        }
                                        pending_progress.insert(u.media_id.clone(), u);
                                    }
                                    if phase_changed && !pending_progress.is_empty() {
                                        let batch: Vec<_> = pending_progress.drain().map(|(_, v)| v).collect();
                                        let _ = app_handle.emit("telepulse://progress-batch", batch);
                                    }
                                }
                                Ok(EngineEvent::MemoryTrimmed { telemetry, .. }) => {
                                    let _ = app_handle.emit("telepulse://memory-trimmed", telemetry);
                                }
                                Ok(EngineEvent::ErrorOccurred { .. }) => {}
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        _ = flush_tick.tick(), if !pending_progress.is_empty() => {
                            let batch: Vec<_> = pending_progress.drain().map(|(_, v)| v).collect();
                            let _ = app_handle.emit("telepulse://progress-batch", batch);
                        }
                    }
                }
            });

            let daily_quota = Arc::new(DailyQuotaVault::open_default_or_degraded());
            let owned_media = Arc::new(OwnedMediaRegistry::load(&data_dir));
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let boss_hotkey = {
                let boss_app = app.handle().clone();
                BossHotkeyController::spawn(&settings.boss_hotkey, move || {
                    toggle_boss_hide_window(&boss_app);
                })
            };
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let boss_hotkey = BossHotkeyController::spawn("", || {});
            let state = Arc::new(AppState {
                runtime,
                media_server,
                ext_downloads,
                daily_quota,
                video_key_index: Mutex::new(HashMap::new()),
                owned_media,
                file_lifecycle_lock: Arc::new(Mutex::new(())),
                user_picked_paths: Mutex::new(HashSet::new()),
                staged_imports: Mutex::new(HashMap::new()),
                next_upload_seq: std::sync::atomic::AtomicU64::new(1),
                data_dir,
                default_download_dir,
                settings: Mutex::new(settings),
                ui_session_counter: std::sync::atomic::AtomicU64::new(1),
                ui_save_lock: tokio::sync::Mutex::new((0, 0)),
                ui_state_frozen: AtomicBool::new(false),
                next_download_run_id: std::sync::atomic::AtomicU64::new(1),
                active_download_runs: Mutex::new(HashMap::new()),
                tg_pre_download_cancels: Mutex::new(HashMap::new()),
                active_tg_target_ids: Mutex::new(HashMap::new()),
                thumb_sem: Arc::new(tokio::sync::Semaphore::new(4)),
                boss_hotkey,
                is_boss_hidden: AtomicBool::new(false),
            });
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            win_minimize,
            win_toggle_maximize,
            win_close,
            win_is_maximized,
            win_boss_hide,
            win_set_privacy_title,
            get_bootstrap_state,
            get_quota_status_cmd,
            reset_daily_quota_vault_cmd,
            get_multi_platform_status_cmd,
            get_diag_logs_cmd,
            clear_diag_logs_cmd,
            open_diag_log_dir_cmd,
            save_app_settings,
            set_download_dir_cmd,
            save_ui_state_cmd,
            pick_directory,
            pick_executable,
            pick_cookies_file,
            pick_local_video_cmd,
            pick_local_videos_cmd,
            check_local_files_meta_cmd,
            import_local_video_path_cmd,
            import_local_video_bytes_cmd,
            begin_import_local_video_cmd,
            append_import_local_video_chunk_cmd,
            finish_import_local_video_cmd,
            abort_import_local_video_cmd,
            get_disk_free_bytes_cmd,
            read_licenses_text,
            detect_local_proxies_cmd,
            test_proxy_connection_cmd,
            connect_telegram_cmd,
            export_or_poll_qr_login_cmd,
            send_phone_code_cmd,
            verify_phone_code_cmd,
            verify_2fa_password_cmd,
            logout_telegram_cmd,
            list_saved_telegram_accounts_cmd,
            begin_add_telegram_account_cmd,
            switch_telegram_account_cmd,
            remove_saved_telegram_account_cmd,
            resolve_link_cmd,
            list_joined_chats_cmd,
            scan_chat_videos_cmd,
            sync_saved_messages_cmd,
            trim_memory_cmd,
            get_cache_stats_cmd,
            clear_app_cache_cmd,
            remove_media_cache_cmd,
            export_to_public_media_cmd,
            start_download_cmd,
            pause_download_cmd,
            cancel_download_cmd,
            set_download_concurrency_cmd,
            get_resume_bitmap_cmd,
            prepare_stream_playback_cmd,
            detect_players_cmd,
            launch_player_cmd,
            reveal_in_explorer_cmd,
            trash_local_file_cmd,
            open_local_file_cmd,
            open_external_url_cmd,
            ensure_media_thumbnail_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running TelePulse Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_desc(media_id: &str, chat_id: i64, message_id: i64, file_name: &str) -> MediaDescriptor {
        MediaDescriptor {
            media_id: MediaId(media_id.into()),
            tdlib_file_id: 0,
            chat_id,
            message_id,
            title: file_name.into(),
            source_label: "Telegram 收藏夹".into(),
            original_link: "tg://saved".into(),
            video: VideoStreamMeta {
                file_name: file_name.into(),
                mime_type: "video/mp4".into(),
                file_size_bytes: 1024,
                duration_secs: 10,
                width: 1920,
                height: 1080,
                video_codec: "h264".into(),
                audio_codec: "aac".into(),
                supports_streaming: true,
                dc_id: 5,
            },
            protection: ProtectionPolicy {
                user_has_view_permission: true,
                can_be_saved: true,
                chat_has_protected_content: false,
                is_self_destructing: false,
            },
            media_album_id: None,
            loopback_stream_url: None,
        }
    }

    #[test]
    fn telegram_resume_matching_picks_exact_id_over_earlier_same_filename_and_rejects_name_only() {
        let first_wrong = mk_desc("tg:live_100_11", 100, 11, "video.mp4");
        let second_target = mk_desc("tg:live_100_22", 100, 22, "video.mp4");

        // 收藏夹里有两个同名 video.mp4 且目标排在第二位：必须命中精确 media_id (22)，绝不误选排在前面的 11（修复 P1 #5）
        let matched = match_telegram_resume_candidate(
            vec![first_wrong.clone(), second_target.clone()],
            "tg:live_100_22",
            22,
        )
        .unwrap();
        assert_eq!(matched.media_id.0, "tg:live_100_22");
        assert_eq!(matched.message_id, 22);

        // 若目标消息已删除，仅剩同名其他消息 11：必须报错拒绝，绝不能靠同名 video.mp4 错把 11 登记到 22 名下！
        let err = match_telegram_resume_candidate(vec![first_wrong], "tg:live_100_22", 22);
        assert!(err.is_err());

        // 若预期 media_id 已携带具体 doc_id（如 tg:live_100_22_999），原消息附件被编辑替换为另一个视频（tg:live_100_22_888）时，
        // 即使 (chat_id, message_id) 仍相同且只有 1 条视频，也必须明确报错拒绝，绝不跨 doc_id 错配！（修复 R6 #5）
        let swapped = mk_desc("tg:live_100_22_888", 100, 22, "swapped.mp4");
        let err_swapped = match_telegram_resume_candidate(vec![swapped], "tg:live_100_22_999", 22);
        assert!(err_swapped.is_err());
    }

    #[test]
    fn images_do_not_consume_daily_video_quota_while_third_video_blocks() {
        let vault_dir = std::env::temp_dir().join(format!("tp_oss_quota_img_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault_dir);
        let vault = DailyQuotaVault::open_at(vault_dir.clone()).unwrap();

        let mut img_items = Vec::new();
        for i in 0..10 {
            let mut d = mk_desc(&format!("tg:photo_1_{i}"), 1, i, &format!("pic_{i}.jpg"));
            d.video.mime_type = "image/jpeg".into();
            d.original_link = format!("https://t.me/chan/{i}");
            img_items.push(d);
        }
        let kept_imgs = filter_resolved_items_with_video_quota(
            &vault,
            "https://t.me/chan/album",
            img_items,
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(kept_imgs.len(), 10);
        assert_eq!(vault.snapshot().daily_used, 0);

        let mut v1 = mk_desc("tg:live_1_101", 1, 101, "v1.mp4");
        v1.original_link = "https://t.me/chan/101".into();
        let mut v2 = mk_desc("tg:live_1_102", 1, 102, "v2.mp4");
        v2.original_link = "https://t.me/chan/102".into();
        let mut v3 = mk_desc("tg:live_1_103", 1, 103, "v3.mp4");
        v3.original_link = "https://t.me/chan/103".into();

        filter_resolved_items_with_video_quota(&vault, "https://t.me/chan/101", vec![v1], |_, _, _| {}).unwrap();
        filter_resolved_items_with_video_quota(&vault, "https://t.me/chan/102", vec![v2], |_, _, _| {}).unwrap();
        assert_eq!(vault.snapshot().daily_used, 2);

        let third_err = filter_resolved_items_with_video_quota(&vault, "https://t.me/chan/103", vec![v3], |_, _, _| {});
        assert!(third_err.is_err());

        let mut img_11 = mk_desc("tg:photo_1_11", 1, 111, "pic_11.heif");
        img_11.video.mime_type = "image/heic".into();
        img_11.original_link = "https://t.me/chan/111".into();
        assert!(filter_resolved_items_with_video_quota(&vault, "https://t.me/chan/111", vec![img_11], |_, _, _| {}).is_ok());

        let _ = std::fs::remove_dir_all(&vault_dir);
    }
}
